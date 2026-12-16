// src-tauri/src/pipeline.rs
// Orquestração da tradução: parser → proteção de tags → lotes → Gemini → checkpoint →
// restauração das tags → escrita do arquivo final.
//
// É aqui que moram as decisões de "o que fazer quando dá errado": esperar e repetir,
// dividir o lote, salvar o progresso e parar, ou seguir em frente deixando uma fala no
// idioma original. Nenhuma delas pode travar o processo inteiro nem derrubar o app.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::archive;
use crate::batcher::{self, Batch};
use crate::checkpoint::{self, Checkpoint};
use crate::config::{self, AppConfig};
use crate::error::{Result, SubLocError};
use crate::provider::{CallError, ClientSettings, Provider, ProviderKind, ProviderProfile};
use crate::parser::{self, SubtitleFile};
use crate::providers;
use crate::usage;
use crate::tag_protector;
use crate::writer;

/// Nomes dos eventos que o frontend escuta com `listen()`.
pub mod events {
    pub const LOG: &str = "subloc://log";
    pub const PROGRESS: &str = "subloc://progress";
    pub const WAITING: &str = "subloc://waiting";
    pub const DAILY_LIMIT: &str = "subloc://daily-limit";
    pub const FINISHED: &str = "subloc://finished";
    /// Provedor em uso e quanto de cota sobrou nele.
    pub const PROVIDER: &str = "subloc://provider";
}

/// Até onde um lote problemático pode ser dividido antes de desistir dele.
const MAX_SPLIT_DEPTH: u32 = 3;
/// Teto de termos carregados no glossário (cada termo custa tokens em todo lote).
const MAX_GLOSSARY: usize = 60;
/// Espera do backoff exponencial, em segundos, por tentativa.
const BACKOFF_SECS: [u64; 6] = [5, 10, 20, 40, 80, 120];
/// Quantos 503 seguidos até parar de insistir no mesmo modelo e trocar de modelo.
const SOBRECARGAS_ANTES_DE_TROCAR: u32 = 3;
/// Teto de trocas automáticas de modelo numa execução.
const MAX_TROCAS_DE_MODELO: u32 = 3;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationSummary {
    pub output_path: String,
    pub total_events: usize,
    pub translated: usize,
    /// Falas sem nada a traduzir (só formatação, desenho vetorial, símbolos).
    pub skipped: usize,
    /// Falas que nem depois das tentativas e divisões voltaram traduzidas — saem no
    /// idioma original, em vez de sair vazias.
    pub failed: usize,
    /// Tags de formatação que o modelo deixou cair pelo caminho.
    pub lost_tags: usize,
    pub elapsed_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleInfo {
    pub path: String,
    pub file_name: String,
    /// Compactado de onde esta legenda foi extraida, quando foi o caso.
    pub source_archive: Option<String>,
    pub format: String,
    pub encoding: String,
    pub total_events: usize,
    pub translatable_events: usize,
    pub suggested_output: String,
    /// Há progresso salvo para este arquivo?
    pub checkpoint_events: Option<usize>,
    pub checkpoint_updated_at: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct LogPayload {
    level: &'static str,
    message: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProgressPayload {
    stage: &'static str,
    done: usize,
    total: usize,
    batches_done: usize,
    batches_total: usize,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ProviderPayload {
    label: String,
    /// Requisicoes que este app fez hoje com este provedor.
    requests: u32,
    /// Quantas ainda cabem hoje, quando da para saber.
    remaining: Option<u32>,
    limit: Option<u32>,
    exhausted: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct WaitingPayload {
    seconds_left: u64,
    reason: String,
}

fn log(app: &AppHandle, level: &'static str, message: impl Into<String>) {
    let _ = app.emit(events::LOG, LogPayload { level, message: message.into() });
}

/// Resultado de abrir o que o usuário arrastou: ou já é uma legenda, ou é um compactado
/// com mais de uma legenda dentro e só ele pode dizer qual serve.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Opened {
    Subtitle(SubtitleInfo),
    Choice { archive: String, entries: Vec<ArchiveChoice> },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveChoice {
    /// Caminho do arquivo já extraído (é o que volta em `open_archive_entry`).
    pub path: String,
    /// Nome para mostrar na lista.
    pub name: String,
}

/// Abre o que o usuário arrastou ou escolheu.
///
/// Sendo um compactado, as legendas de dentro são extraídas para uma pasta do app. Com
/// uma só, ela é aberta direto; com várias (episódios, versões de sincronia), a escolha
/// volta para a tela.
pub fn open(app: &AppHandle, path: &str) -> Result<Opened> {
    let caminho = Path::new(path);
    if !archive::is_archive(caminho) {
        return Ok(Opened::Subtitle(inspect(app, path, None)?));
    }

    let destino = archive::extraction_dir(&config::data_dir(app)?, caminho);
    let legendas = archive::extract_subtitles(caminho, &destino)?;
    let nome_do_pacote = caminho
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string());

    match legendas.len() {
        0 => Err(SubLocError::NoSubtitleInArchive(nome_do_pacote)),
        1 => Ok(Opened::Subtitle(inspect(
            app,
            &legendas[0].to_string_lossy(),
            Some(path),
        )?)),
        _ => Ok(Opened::Choice {
            archive: path.to_string(),
            entries: legendas
                .iter()
                .map(|p| ArchiveChoice {
                    path: p.to_string_lossy().to_string(),
                    name: p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                })
                .collect(),
        }),
    }
}

/// Lê o arquivo só para mostrar na UI o que ele tem, antes de gastar cota com ele.
///
/// `archive` é o compactado de onde a legenda saiu, quando foi esse o caso: é ele que
/// define em que pasta o arquivo traduzido vai ser gravado.
pub fn inspect(app: &AppHandle, path: &str, archive: Option<&str>) -> Result<SubtitleInfo> {
    let subtitle = parser::load_subtitle(path)?;
    let cfg = config::load_config(app)?;

    let prepared = batcher::prepare(&subtitle.events, &|_| false);
    let saved = checkpoint::load(app, &subtitle);
    let pasta_de_saida = archive.map(Path::new).and_then(Path::parent);

    Ok(SubtitleInfo {
        path: subtitle.path.to_string_lossy().to_string(),
        file_name: subtitle
            .path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        source_archive: archive.map(str::to_string),
        format: subtitle.format.label().to_string(),
        encoding: subtitle.encoding.clone(),
        total_events: subtitle.events.len(),
        translatable_events: prepared.items.len(),
        suggested_output: writer::suggest_output_path(
            &subtitle.path,
            &cfg.output_suffix,
            pasta_de_saida,
        )
        .to_string_lossy()
        .to_string(),
        checkpoint_events: saved.as_ref().map(|c| c.translations.len()),
        checkpoint_updated_at: saved.as_ref().map(|c| c.updated_at.clone()),
    })
}

/// Apaga o progresso salvo de um arquivo (o usuário pediu para recomeçar do zero).
pub fn discard_checkpoint(app: &AppHandle, path: &str) -> Result<()> {
    let subtitle = parser::load_subtitle(path)?;
    checkpoint::clear(app, &subtitle)
}

/// Monta o cliente de um provedor, ja com o que o app aprendeu sobre aquele modelo.
fn criar_cliente(
    app: &AppHandle,
    cfg: &AppConfig,
    perfil: &ProviderProfile,
) -> Result<Provider> {
    Provider::new(
        perfil,
        ClientSettings {
            api_key: perfil.api_key.clone(),
            model: perfil.model.clone(),
            system_prompt: config::system_prompt(app),
            source_lang_hint: cfg.source_lang_hint.clone(),
            degradation: config::load_model_quirk(app, &perfil.model),
            exhausted_models: usage::exhausted_models(app, &perfil.id),
            base_url: perfil.effective_base_url(),
        },
    )
}

/// Traduz o arquivo inteiro.
pub async fn run(
    app: AppHandle,
    cancel: Arc<AtomicBool>,
    path: String,
    output_path: Option<String>,
    resume: bool,
) -> Result<TranslationSummary> {
    let inicio = Instant::now();
    cancel.store(false, Ordering::SeqCst);

    let cfg = config::load_config(&app)?;
    let subtitle = parser::load_subtitle(&path)?;

    // Ordem de preferencia definida pelo usuario, tirando o que ja se esgotou hoje.
    let todos = providers::load(&app, &cfg).usaveis();
    if todos.is_empty() {
        return Err(SubLocError::MissingApiKey);
    }
    let disponiveis: Vec<ProviderProfile> = todos
        .iter()
        .filter(|p| !usage::is_exhausted(&app, &p.id))
        .cloned()
        .collect();
    let Some(primeiro) = disponiveis.first().cloned() else {
        log(&app, "warn", "Todos os provedores configurados ja esgotaram a cota de hoje.");
        return Err(SubLocError::DailyLimit);
    };
    let client = criar_cliente(&app, &cfg, &primeiro)?;

    log(
        &app,
        "info",
        format!(
            "{} — {} ({} falas, lido como {})",
            subtitle.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            subtitle.format.label(),
            subtitle.events.len(),
            subtitle.encoding
        ),
    );

    // Progresso salvo: retomar só se o usuário quis e se ele ainda bate com o arquivo.
    let mut state = match resume.then(|| checkpoint::load(&app, &subtitle)).flatten() {
        Some(saved) => {
            log(
                &app,
                "success",
                format!("Retomando progresso salvo: {} falas já traduzidas.", saved.translations.len()),
            );
            saved
        }
        None => {
            let _ = checkpoint::clear(&app, &subtitle);
            Checkpoint::new(&subtitle, &primeiro.label())
        }
    };

    let ja_traduzidos: HashSet<usize> = state.translations.keys().copied().collect();
    let prepared = batcher::prepare(&subtitle.events, &|id| ja_traduzidos.contains(&id));
    let tags_por_evento: BTreeMap<usize, Vec<String>> = prepared
        .items
        .iter()
        .map(|i| (i.event_id, i.tags.clone()))
        .collect();

    let batches = batcher::build_batches(&prepared.items, cfg.batch_size, cfg.max_tokens_per_batch);
    let total_pendente = prepared.items.len();

    if !prepared.skipped.is_empty() {
        log(
            &app,
            "info",
            format!("{} falas sem texto a traduzir (só formatação) seguem como estão.", prepared.skipped.len()),
        );
    }
    log(
        &app,
        "info",
        format!("{total_pendente} falas em {} lotes, usando {}.", batches.len(), primeiro.label()),
    );
    if disponiveis.len() > 1 {
        log(
            &app,
            "info",
            format!(
                "Reserva se a cota acabar: {}.",
                disponiveis[1..].iter().map(|p| p.label()).collect::<Vec<_>>().join(", ")
            ),
        );
    }

    let mut executor = Executor {
        app: app.clone(),
        cancel: cancel.clone(),
        cfg: &cfg,
        client,
        perfis: disponiveis,
        perfil_atual: 0,
        subtitle: &subtitle,
        tags_por_evento: &tags_por_evento,
        falhas: HashSet::new(),
        tags_perdidas: 0,
        concluidos: 0,
        total: total_pendente,
        lotes_total: batches.len(),
        lotes_feitos: 0,
        ultima_chamada: None,
        trocas_de_modelo: 0,
        esperas_por_limite: 0,
    };

    let resultado = executor.process_all(batches, &mut state).await;

    // Aconteça o que acontecer, o que já foi traduzido fica salvo.
    let _ = checkpoint::save(&app, &subtitle, &mut state);

    if let Err(err) = resultado {
        // Interrompido: dizer exatamente o que sobrou salvo, em vez de prometer um
        // "progresso salvo" genérico que pode não ter fala nenhuma dentro.
        if matches!(err, SubLocError::Cancelled) {
            log(
                &app,
                "warn",
                match state.translations.len() {
                    0 => "Cancelado antes de qualquer fala ser traduzida.".to_string(),
                    n => format!("Cancelado. {n} falas traduzidas ficaram salvas — reabra o arquivo para continuar."),
                },
            );
        }
        if matches!(err, SubLocError::DailyLimit) {
            let _ = app.emit(events::DAILY_LIMIT, LogPayload {
                level: "warn",
                message: format!(
                    "Limite diário gratuito atingido. {} falas já traduzidas foram salvas — reabra este arquivo mais tarde para continuar.",
                    state.translations.len()
                ),
            });
        }
        return Err(err);
    }

    let falhas = executor.falhas.len();
    let tags_perdidas = executor.tags_perdidas;

    let destino = output_path
        .map(PathBuf::from)
        .unwrap_or_else(|| writer::suggest_output_path(&subtitle.path, &cfg.output_suffix, None));

    emit_progress(&app, "gravando", executor.concluidos, total_pendente, executor.lotes_feitos, executor.lotes_total);
    // Se o original já vinha com BOM, o arquivo traduzido mantém — trocar isso pode
    // mudar como um player antigo lê o arquivo, e a ideia é preservar tudo que der.
    writer::write_subtitle(&subtitle, &state.translations, &destino, cfg.write_bom || subtitle.had_bom)?;

    // Terminou com sucesso: o progresso salvo não serve mais para nada.
    let _ = checkpoint::clear(&app, &subtitle);

    if falhas > 0 {
        log(&app, "warn", format!("{falhas} falas não voltaram traduzidas e ficaram no idioma original."));
    }
    if tags_perdidas > 0 {
        log(&app, "warn", format!("{tags_perdidas} tags de formatação foram perdidas pelo modelo."));
    }

    let summary = TranslationSummary {
        output_path: destino.to_string_lossy().to_string(),
        total_events: subtitle.events.len(),
        translated: state.translations.len(),
        skipped: prepared.skipped.len(),
        failed: falhas,
        lost_tags: tags_perdidas,
        elapsed_secs: inicio.elapsed().as_secs(),
    };
    log(&app, "success", format!("Concluído em {}s → {}", summary.elapsed_secs, summary.output_path));
    let _ = app.emit(events::FINISHED, summary.clone());

    Ok(summary)
}

fn emit_progress(
    app: &AppHandle,
    stage: &'static str,
    done: usize,
    total: usize,
    batches_done: usize,
    batches_total: usize,
) {
    let _ = app.emit(
        events::PROGRESS,
        ProgressPayload { stage, done, total, batches_done, batches_total },
    );
}

/// Estado mutável de uma execução. Separado de `run` só para o laço de lotes não virar
/// uma função de duzentas linhas com dez variáveis soltas.
struct Executor<'a> {
    app: AppHandle,
    cancel: Arc<AtomicBool>,
    cfg: &'a AppConfig,
    /// Cliente do provedor em uso agora. Trocado quando a cota de um acaba.
    client: Provider,
    /// Provedores disponiveis nesta execucao, na ordem de preferencia.
    perfis: Vec<ProviderProfile>,
    perfil_atual: usize,
    subtitle: &'a SubtitleFile,
    tags_por_evento: &'a BTreeMap<usize, Vec<String>>,
    falhas: HashSet<usize>,
    tags_perdidas: usize,
    concluidos: usize,
    total: usize,
    lotes_total: usize,
    lotes_feitos: usize,
    /// Quando a última requisição foi disparada, para espaçar as seguintes sem somar
    /// espera desnecessária.
    ultima_chamada: Option<Instant>,
    /// Quantas vezes o modelo já foi trocado automaticamente nesta execução.
    trocas_de_modelo: u32,
    /// Esperas seguidas por limite por minuto, para a espera crescer em vez de repetir.
    esperas_por_limite: u32,
}

impl Executor<'_> {
    async fn process_all(&mut self, batches: Vec<Batch>, state: &mut Checkpoint) -> Result<()> {
        for batch in batches {
            self.cancelado()?;
            let numero = batch.index + 1;
            log(
                &self.app,
                "info",
                format!("Traduzindo lote {numero}/{} ({} falas)...", self.lotes_total, batch.items.len()),
            );

            self.process_batch(batch, state).await?;

            self.lotes_feitos += 1;
            checkpoint::save(&self.app, self.subtitle, state)?;
            emit_progress(
                &self.app,
                "traduzindo",
                self.concluidos,
                self.total,
                self.lotes_feitos,
                self.lotes_total,
            );
        }
        Ok(())
    }

    /// Traduz um lote, insistindo, esperando e dividindo conforme o tipo de falha.
    async fn process_batch(&mut self, batch: Batch, state: &mut Checkpoint) -> Result<()> {
        // Fila de trabalho em vez de recursão: um lote que falha entra de volta aqui
        // partido ao meio, e um lote que volta incompleto reentra só com o que faltou.
        let mut fila: VecDeque<(Batch, u32)> = VecDeque::from([(batch, 0u32)]);

        while let Some((lote, profundidade)) = fila.pop_front() {
            let mut tentativa = 0u32;

            loop {
                self.cancelado()?;
                self.pausa_entre_chamadas().await?;

                self.ultima_chamada = Some(Instant::now());
                usage::record_request(&self.app, &self.perfil().id);
                let resposta = self.client.attempt(&lote, &state.glossary_entries()).await;
                usage::record_quota(&self.app, &self.perfil().id, self.client.last_quota());
                self.emitir_consumo();

                match resposta {
                    Ok(resultado) => {
                        self.esperas_por_limite = 0;
                        let faltando = self.apply(&lote, resultado, state);
                        if !faltando.items.is_empty() {
                            if profundidade < MAX_SPLIT_DEPTH {
                                log(
                                    &self.app,
                                    "warn",
                                    format!("{} falas não voltaram na resposta; repetindo só elas.", faltando.items.len()),
                                );
                                fila.push_back((faltando, profundidade + 1));
                            } else {
                                self.marcar_falhas(&faltando);
                            }
                        }
                        break;
                    }
                    Err(CallError::DailyLimit) => {
                        // Esperar nao resolve cota de dia. Mas onde a cota e contada por
                        // modelo — Groq e Gemini —, os outros modelos deste mesmo provedor
                        // continuam com o teto intacto: ir direto para o proximo provedor
                        // desperdicaria justamente a maior reserva disponivel.
                        if !self.esgotou_o_modelo().await? {
                            return Err(SubLocError::DailyLimit);
                        }
                        tentativa = 0;
                    }
                    Err(CallError::Fatal(mensagem)) => return Err(SubLocError::Api(mensagem)),
                    Err(CallError::ModelNotFound(antigo)) => {
                        // O Google aposentou o nome. Pergunta qual existe hoje e segue.
                        if !self.trocar_de_modelo(&format!("o modelo \"{antigo}\" não existe mais")).await? {
                            return Err(SubLocError::Api(format!(
                                "o modelo \"{antigo}\" não existe para esta chave e não há outro Flash disponível."
                            )));
                        }
                    }
                    Err(CallError::Overloaded) => {
                        // 503 é capacidade do lado do Google, não problema do lote: dividir
                        // não ajudaria. Espera algumas vezes e, se insistir, troca de modelo
                        // — modelo recém-lançado vive sobrecarregado, e um da geração
                        // anterior costuma estar livre.
                        tentativa += 1;
                        let modelo = self.client.model();

                        if tentativa >= SOBRECARGAS_ANTES_DE_TROCAR
                            && self
                                .trocar_de_modelo(&format!("\"{modelo}\" segue sobrecarregado"))
                                .await?
                        {
                            tentativa = 0;
                            continue;
                        }

                        if tentativa >= self.cfg.max_retries {
                            // Serviço inteiro congestionado: outro provedor costuma estar livre.
                            if self.trocar_de_provedor()? {
                                tentativa = 0;
                                continue;
                            }
                            log(
                                &self.app,
                                "error",
                                format!(
                                    "Todos os provedores seguem sobrecarregados; {} falas ficam no idioma original.",
                                    lote.items.len()
                                ),
                            );
                            self.marcar_falhas(&lote);
                            break;
                        }

                        self.esperar(
                            Duration::from_secs(backoff_secs(tentativa - 1)),
                            &format!("\"{modelo}\" sobrecarregado no servidor do Google"),
                        )
                        .await?;
                    }
                    Err(CallError::TooLong) => {
                        // A resposta não coube no teto do modelo. Repetir do mesmo tamanho
                        // daria no mesmo e gastaria cota à toa — dividir é o que resolve.
                        match batcher::split(&lote) {
                            Some((a, b)) if profundidade < MAX_SPLIT_DEPTH => {
                                log(
                                    &self.app,
                                    "warn",
                                    format!(
                                        "Resposta cortada no meio; dividindo o lote de {} falas em dois.",
                                        lote.items.len()
                                    ),
                                );
                                fila.push_back((a, profundidade + 1));
                                fila.push_back((b, profundidade + 1));
                            }
                            _ => {
                                // Dividir chegou ao fim e ainda não cabe: o teto de saída
                                // deste modelo é baixo demais para legenda. Outro modelo
                                // do mesmo provedor costuma ter um teto bem maior.
                                let modelo = self.client.model();
                                if self
                                    .trocar_de_modelo(&format!(
                                        "\"{modelo}\" não comporta nem lotes pequenos"
                                    ))
                                    .await?
                                {
                                    tentativa = 0;
                                    continue;
                                }
                                log(
                                    &self.app,
                                    "error",
                                    format!(
                                        "{} falas não couberam na resposta nem divididas; ficam no idioma original.",
                                        lote.items.len()
                                    ),
                                );
                                self.marcar_falhas(&lote);
                            }
                        }
                        break;
                    }
                    Err(CallError::RateLimited { retry_after, detail }) => {
                        // Limite por minuto não conta como tentativa gasta do lote: não é
                        // problema dele, é só o relógio da cota. Mas a espera precisa
                        // crescer, senão o app fica batendo de 10 em 10 segundos na mesma
                        // parede — e cada batida dessas consome uma requisição.
                        self.esperas_por_limite += 1;
                        let espera = retry_after.unwrap_or_else(|| {
                            Duration::from_secs(backoff_secs(self.esperas_por_limite - 1))
                        });
                        let motivo = detail.unwrap_or_else(|| "limite de requisições atingido".to_string());
                        self.esperar(espera, &motivo).await?;
                    }
                    Err(CallError::Transient(mensagem)) => {
                        // Pode ter sido uma degradacao de payload: anota o que funcionou
                        // para a proxima execucao ja nascer sabendo.
                        self.lembrar_ajuste_do_modelo();
                        tentativa += 1;
                        if tentativa >= self.cfg.max_retries {
                            match batcher::split(&lote) {
                                Some((a, b)) if profundidade < MAX_SPLIT_DEPTH => {
                                    log(
                                        &self.app,
                                        "warn",
                                        format!("Lote falhou ({mensagem}); dividindo em dois e tentando de novo."),
                                    );
                                    fila.push_back((a, profundidade + 1));
                                    fila.push_back((b, profundidade + 1));
                                }
                                _ => {
                                    log(
                                        &self.app,
                                        "error",
                                        format!("Desistindo de {} falas ({mensagem}); elas ficam no idioma original.", lote.items.len()),
                                    );
                                    self.marcar_falhas(&lote);
                                }
                            }
                            break;
                        }
                        log(&self.app, "warn", format!("Falha no lote ({mensagem}); tentativa {tentativa}."));
                        self.esperar(Duration::from_secs(backoff_secs(tentativa - 1)), &mensagem).await?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Guarda as traduções recebidas e devolve um lote com as falas que não vieram.
    fn apply(
        &mut self,
        lote: &Batch,
        resultado: crate::provider::TranslationResult,
        state: &mut Checkpoint,
    ) -> Batch {
        let mut faltando = Batch { index: lote.index, items: Vec::new() };

        for item in &lote.items {
            let Some(traduzido) = resultado.translations.get(&item.local_id) else {
                faltando.items.push(item.clone());
                continue;
            };
            let tags = self
                .tags_por_evento
                .get(&item.event_id)
                .cloned()
                .unwrap_or_default();
            let (texto, perdidas) = tag_protector::restore(traduzido, &tags);
            self.tags_perdidas += perdidas;
            state.translations.insert(item.event_id, texto);
            self.falhas.remove(&item.event_id);
            self.concluidos += 1;
        }

        if self.cfg.use_glossary {
            state.merge_glossary(&resultado.glossary, MAX_GLOSSARY);
        }

        // A numeração local precisa recomeçar do 1 no lote de repescagem.
        for (i, item) in faltando.items.iter_mut().enumerate() {
            item.local_id = i + 1;
        }
        faltando
    }

    /// Manda para a tela quanto de cota ja foi gasto do provedor em uso.
    fn emitir_consumo(&self) {
        let uso = usage::load(&self.app).do_perfil(&self.perfil().id);
        let _ = self.app.emit(
            events::PROVIDER,
            ProviderPayload {
                label: self.perfil().label(),
                requests: uso.requests,
                remaining: uso.restantes(),
                limit: uso.limit,
                exhausted: uso.exhausted,
            },
        );
    }

    /// Provedor em uso agora.
    fn perfil(&self) -> &ProviderProfile {
        &self.perfis[self.perfil_atual]
    }

    /// O modelo em uso acabou a cota do dia. Tenta outro do mesmo provedor e, só quando
    /// não sobrar nenhum, passa ao provedor seguinte.
    ///
    /// Devolve `false` quando não há mais nada a tentar em lugar nenhum.
    async fn esgotou_o_modelo(&mut self) -> Result<bool> {
        let perfil = self.perfil().clone();
        let modelo = self.client.model();
        usage::mark_model_exhausted(&self.app, &perfil.id, &modelo);

        if perfil.kind.cota_por_modelo() && self.trocas_de_modelo < MAX_TROCAS_DE_MODELO {
            if let Some(novo) = self.client.switch_to_next_model().await? {
                self.trocas_de_modelo += 1;
                log(
                    &self.app,
                    "warn",
                    format!("\"{modelo}\" esgotou a cota de hoje; seguindo com \"{novo}\" no mesmo provedor."),
                );
                self.persistir_modelo(&novo);
                return Ok(true);
            }
        }

        // Sem modelo sobrando aqui: o provedor inteiro acabou por hoje.
        usage::mark_exhausted(&self.app, &perfil.id);
        log(&self.app, "warn", format!("{} esgotou a cota de hoje.", perfil.label()));
        self.trocar_de_provedor()
    }

    /// Passa para o próximo provedor da fila do usuário.
    ///
    /// Devolve `false` quando não há mais nenhum — aí o pipeline salva o progresso e para,
    /// que é o mesmo comportamento de antes de existir mais de um provedor.
    fn trocar_de_provedor(&mut self) -> Result<bool> {
        let proximo = self.perfis.iter().enumerate().skip(self.perfil_atual + 1).find(|(_, p)| {
            !usage::is_exhausted(&self.app, &p.id)
        });

        let Some((indice, perfil)) = proximo else {
            return Ok(false);
        };
        let perfil = perfil.clone();

        self.client = criar_cliente(&self.app, self.cfg, &perfil)?;
        self.perfil_atual = indice;
        // Contadores de modelo são do provedor anterior; o novo começa do zero.
        self.trocas_de_modelo = 0;
        log(&self.app, "success", format!("Seguindo com {}.", perfil.label()));
        Ok(true)
    }

    /// Passa para o próximo modelo Flash disponível e conta a troca no log.
    ///
    /// Devolve `false` quando não há mais alternativa — aí quem chamou decide se desiste
    /// do lote ou da tradução inteira. O teto de trocas existe para o app não ficar
    /// varrendo a lista de modelos indefinidamente quando a API inteira está ruim.
    async fn trocar_de_modelo(&mut self, motivo: &str) -> Result<bool> {
        if self.trocas_de_modelo >= MAX_TROCAS_DE_MODELO {
            return Ok(false);
        }
        let Some(novo) = self.client.switch_to_next_model().await? else {
            log(&self.app, "warn", format!("{motivo}, e não há outro modelo Flash para esta chave."));
            return Ok(false);
        };

        self.trocas_de_modelo += 1;
        log(&self.app, "warn", format!("{motivo}; trocando para \"{novo}\"."));
        self.persistir_modelo(&novo);
        // Cada modelo tem as suas manias: recomeca do que ja se sabe sobre este.
        self.client
            .set_degradation_level(config::load_model_quirk(&self.app, &novo));
        Ok(true)
    }

    /// Anota o nivel de degradacao que este modelo exigiu, para a proxima execucao nao
    /// gastar requisicao redescobrindo.
    fn lembrar_ajuste_do_modelo(&self) {
        config::save_model_quirk(&self.app, &self.client.model(), self.client.degradation_level());
    }

    /// Grava o modelo novo na configuração, para a próxima execução já nascer certa.
    /// Falhar aqui não pode derrubar a tradução em andamento — no pior caso a troca
    /// acontece de novo na próxima vez.
    fn persistir_modelo(&self, modelo: &str) {
        if let Ok(mut cfg) = config::load_config(&self.app) {
            cfg.model = modelo.to_string();
            let _ = config::save_config(&self.app, &cfg);
        }
    }

    fn marcar_falhas(&mut self, lote: &Batch) {
        for item in &lote.items {
            self.falhas.insert(item.event_id);
        }
    }

    /// Espaça as chamadas para não estourar o limite por minuto da camada gratuita.
    ///
    /// O que importa é o intervalo entre o INÍCIO de duas requisições, não uma pausa fixa
    /// depois de cada uma: quando a chamada anterior já levou mais tempo que a pausa — e
    /// um lote de 60 falas leva de 20s a 2min —, o espaçamento já está cumprido e dormir
    /// mais seria só tempo jogado fora.
    async fn pausa_entre_chamadas(&mut self) -> Result<()> {
        if self.perfil().kind == ProviderKind::LmStudio {
            return Ok(());
        }
        let alvo = Duration::from_millis(self.cfg.delay_ms);
        let Some(anterior) = self.ultima_chamada else {
            return Ok(());
        };
        let decorrido = anterior.elapsed();
        if decorrido >= alvo {
            return Ok(());
        }
        self.dormir(alvo - decorrido, None).await
    }

    async fn esperar(&self, duracao: Duration, motivo: &str) -> Result<()> {
        log(
            &self.app,
            "warn",
            format!("{motivo} — aguardando {}s e tentando de novo.", duracao.as_secs().max(1)),
        );
        self.dormir(duracao, Some(motivo.to_string())).await
    }

    /// Dorme em fatias de meio segundo para o botão "Cancelar" responder na hora e para a
    /// UI poder mostrar a contagem regressiva.
    async fn dormir(&self, duracao: Duration, motivo: Option<String>) -> Result<()> {
        let fim = Instant::now() + duracao;
        let mut ultimo_segundo = u64::MAX;

        while Instant::now() < fim {
            self.cancelado()?;
            let restante = fim.saturating_duration_since(Instant::now());
            let segundos = restante.as_secs() + u64::from(restante.subsec_millis() > 0);

            if let Some(motivo) = &motivo {
                if segundos != ultimo_segundo {
                    ultimo_segundo = segundos;
                    let _ = self.app.emit(
                        events::WAITING,
                        WaitingPayload { seconds_left: segundos, reason: motivo.clone() },
                    );
                }
            }
            tokio::time::sleep(restante.min(Duration::from_millis(500))).await;
        }

        if motivo.is_some() {
            let _ = self.app.emit(
                events::WAITING,
                WaitingPayload { seconds_left: 0, reason: String::new() },
            );
        }
        Ok(())
    }

    fn cancelado(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            Err(SubLocError::Cancelled)
        } else {
            Ok(())
        }
    }
}

fn backoff_secs(tentativa: u32) -> u64 {
    let idx = (tentativa as usize).min(BACKOFF_SECS.len() - 1);
    BACKOFF_SECS[idx]
}
