// src-tauri/src/openai_client.rs
// Cliente para provedores que falam o dialeto da OpenAI — hoje Groq e OpenRouter.
//
// Os dois expõem o mesmo `/chat/completions`, a mesma autenticação por `Bearer` e o
// mesmo formato de resposta; muda a URL base e pouco mais. Por isso um cliente só, e não
// um por serviço.
//
// Como no cliente do Gemini: aqui se faz UMA tentativa e se classifica a falha. Quem
// decide esperar, repetir, dividir o lote ou trocar de provedor é o pipeline.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use serde_json::{json, Value};

use crate::batcher::Batch;
use crate::error::{Result, SubLocError};
use crate::model_rank;
use crate::provider::{
    CallError, ClientSettings, GlossaryEntry, ModelInfo, ProviderKind, QuotaInfo, TranslationResult,
};

/// O que sai da requisição quando o modelo recusa algum campo opcional.
///
/// A lista é curta porque o dialeto da OpenAI tem pouca coisa opcional que importe aqui:
/// o modo JSON (nem todo modelo gratuito implementa) e, no limite, o próprio controle de
/// temperatura.
const NIVEIS_DE_DEGRADACAO: [&str; 3] =
    ["o teto de tamanho da resposta", "o modo JSON", "o ajuste de temperatura"];

/// Teto de tokens da resposta, calculado a partir do tamanho do lote.
///
/// Precisa existir porque o padrao de alguns provedores e curto demais para 60 falas e
/// corta a resposta no meio. Mas nao pode ser um numero grande fixo: o Groq RESERVA o
/// `max_tokens` contra o limite de tokens por minuto, entao pedir 8000 estoura a cota do
/// minuto logo na primeira requisicao, mesmo sem ter gasto nada.
///
/// A conta tem duas partes. O texto traduzido sai ~2x o original em tokens (o portugues
/// e mais longo que o ingles, e acentuacao gasta mais token). E cada fala vem embrulhada
/// em `{"id":12,"text":"..."}`, que custa uns 12 tokens de moldura POR ITEM — num lote de
/// 60 falas isso sozinho ja e 700 tokens, e ignorar essa parte fazia o teto ficar curto e
/// a resposta ser cortada no meio.
fn teto_da_resposta(batch: &Batch, teto_do_modelo: Option<u32>) -> u32 {
    let caracteres: usize = batch.items.iter().map(|i| i.text.chars().count()).sum();
    let entrada = caracteres / 4;
    let moldura = batch.items.len() * 12;
    let pedido = ((entrada * 2 + moldura + 300) as u32).clamp(300, 8000);

    // Quando o proprio provedor ja disse qual e o teto dele, respeita com margem: pedir
    // acima disso nao da resposta maior, da requisicao recusada.
    match teto_do_modelo {
        Some(teto) => pedido.min(teto.saturating_sub(teto / 10).max(200)),
        None => pedido,
    }
}

/// Le o "Limit N" da mensagem de recusa do provedor.
///
/// O Groq recusa com "on output tokens per minute (OTPM): Limit 1000, Requested 1390".
/// Esse 1000 e a informacao mais valiosa da mensagem: com ele o app para de pedir mais do
/// que cabe, em vez de descobrir na tentativa e erro.
fn ler_limite_da_mensagem(mensagem: &str) -> Option<u32> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)limit\s+(\d+)").expect("regex valida"))
        .captures(mensagem)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse().ok())
}

/// A recusa e por a resposta esperada nao caber, e nao por congestionamento?
///
/// A diferenca muda tudo: congestionamento passa com espera, "grande demais" nao passa
/// nunca — so encolhendo o lote. Tratar um como o outro era esperar para sempre.
fn e_grande_demais(mensagem: &str) -> bool {
    let m = mensagem.to_lowercase();
    m.contains("too large")
        || m.contains("expected output token")
        // No modo JSON, uma resposta cortada no meio nao volta como "truncada": volta
        // como JSON invalido, porque o provedor valida o que o modelo produziu. A causa
        // e a mesma e a solucao tambem — encolher o lote.
        || m.contains("failed to validate json")
        || m.contains("failed_generation")
}

pub struct OpenAiClient {
    http: reqwest::Client,
    kind: ProviderKind,
    api_key: String,
    base_url: String,
    model: RwLock<String>,
    system_prompt: String,
    source_lang_hint: String,
    degradacao: AtomicU8,
    /// Saldo de cota informado pelo provedor na última resposta.
    ultima_cota: Mutex<QuotaInfo>,
    /// Modelos já descartados nesta execução ou esgotados hoje — não voltam à fila.
    tentados: Mutex<Vec<String>>,
    /// Teto de tokens de saída que o provedor revelou ao recusar uma requisição.
    teto_de_saida: Mutex<Option<u32>>,
}

impl OpenAiClient {
    pub fn new(kind: ProviderKind, settings: ClientSettings) -> Result<Self> {
        // LM Studio não precisa de chave; para os demais a chave é obrigatória.
        if kind.requer_api_key() && settings.api_key.trim().is_empty() {
            return Err(SubLocError::MissingApiKey);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(240))
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        Ok(Self {
            http,
            kind,
            api_key: settings.api_key.trim().to_string(),
            base_url: settings.base_url,
            model: RwLock::new(settings.model),
            system_prompt: settings.system_prompt,
            source_lang_hint: settings.source_lang_hint.trim().to_string(),
            degradacao: AtomicU8::new(settings.degradation),
            ultima_cota: Mutex::new(QuotaInfo::default()),
            tentados: Mutex::new(settings.exhausted_models),
            teto_de_saida: Mutex::new(None),
        })
    }

    pub fn model(&self) -> String {
        self.model.read().map(|m| m.clone()).unwrap_or_default()
    }

    pub fn degradation_level(&self) -> u8 {
        self.degradacao.load(Ordering::Relaxed)
    }

    pub fn set_degradation_level(&self, nivel: u8) {
        self.degradacao.store(nivel, Ordering::Relaxed);
    }

    fn teto_do_modelo(&self) -> Option<u32> {
        self.teto_de_saida.lock().ok().and_then(|t| *t)
    }

    pub fn last_quota(&self) -> QuotaInfo {
        self.ultima_cota.lock().map(|q| *q).unwrap_or_default()
    }

    /// Passa para o próximo modelo gratuito deste provedor que ainda não foi tentado.
    ///
    /// Serve para o caso que mais importa na prática: no Groq a cota diária é por modelo,
    /// então esgotar um não significa que o provedor acabou — há outros com o teto
    /// intacto, e ir direto para o provedor seguinte desperdiçaria todos eles.
    pub async fn switch_to_next_model(&self) -> Result<Option<String>> {
        // O LM Studio só tem um modelo carregado por vez; não há para onde trocar.
        if self.kind == ProviderKind::LmStudio {
            return Ok(None);
        }
        let atual = self.model();
        if let Ok(mut tentados) = self.tentados.lock() {
            if !tentados.contains(&atual) {
                tentados.push(atual);
            }
        }
        let ja_tentados = self.tentados.lock().map(|t| t.clone()).unwrap_or_default();

        // A lista já vem filtrada: só modelos gratuitos que traduzem texto.
        let disponiveis = Self::list_models(self.kind, &self.api_key, &self.base_url).await?;
        let escolhido = disponiveis
            .iter()
            .filter(|m| !ja_tentados.contains(&m.name))
            .min_by_key(|m| model_rank::ordem(self.kind, &m.name))
            .map(|m| m.name.clone());

        if let Some(novo) = &escolhido {
            if let Ok(mut modelo) = self.model.write() {
                *modelo = novo.clone();
            }
            if let Ok(mut tentados) = self.tentados.lock() {
                tentados.push(novo.clone());
            }
            // Cada modelo tem as suas manias; o ajuste do anterior não vale para este.
            self.degradacao.store(0, Ordering::Relaxed);
        }
        Ok(escolhido)
    }

    /// Modelos que a chave aceita. No OpenRouter, só os gratuitos interessam a este app.
    /// Para o LM Studio, `base_url` é a URL do servidor local e a chave pode estar vazia.
    pub async fn list_models(kind: ProviderKind, api_key: &str, base_url: &str) -> Result<Vec<ModelInfo>> {
        let api_key = api_key.trim();
        if kind.requer_api_key() && api_key.is_empty() {
            return Err(SubLocError::MissingApiKey);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        let mut req = http.get(format!("{base_url}/models"));
        if !api_key.is_empty() {
            req = req.bearer_auth(api_key);
        }
        let response = req
            .send()
            .await
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| SubLocError::Network(e.to_string()))?;
        if !status.is_success() {
            return Err(SubLocError::Api(extract_api_message(&body, status.as_u16())));
        }

        let parsed: Value = serde_json::from_str(&body)?;
        let mut modelos: Vec<ModelInfo> = parsed["data"]
            .as_array()
            .map(|a| a.as_slice())
            .unwrap_or_default()
            .iter()
            .filter_map(|m| {
                let id = m["id"].as_str()?;
                // Este app é de uso gratuito: modelo cobrado nem aparece. No Groq e LM Studio
                // não há o que filtrar — tudo que a chave lista já é gratuito/local.
                let cobra = matches!(kind, ProviderKind::OpenRouter | ProviderKind::OpenCodeZen);
                if cobra && !e_gratuito(m, id) {
                    return None;
                }
                // Para o LM Studio, não filtramos por modalidade — o servidor já tem
                // só o modelo carregado. Para os demais, descartamos transcritores etc.
                if kind != ProviderKind::LmStudio
                    && (!aceita_e_devolve_texto(m) || !model_rank::traduz_texto(id))
                {
                    return None;
                }
                Some(ModelInfo {
                    name: id.to_string(),
                    display_name: m["name"].as_str().unwrap_or(id).to_string(),
                    recommended: model_rank::recomendado(kind, id),
                })
            })
            .collect();

        modelos.sort_by(|a, b| {
            model_rank::ordem(kind, &a.name)
                .cmp(&model_rank::ordem(kind, &b.name))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(modelos)
    }

    pub async fn attempt(
        &self,
        batch: &Batch,
        glossary: &[GlossaryEntry],
    ) -> std::result::Result<TranslationResult, CallError> {
        let url = format!("{}/chat/completions", self.base_url);

        let mut pedido = self
            .http
            .post(&url)
            .bearer_auth(&self.api_key)
            .json(&self.build_payload(batch, glossary));

        if self.kind == ProviderKind::OpenRouter {
            // O OpenRouter usa estes cabeçalhos para identificar o app que chama.
            pedido = pedido
                .header("HTTP-Referer", "https://github.com/HeitorBoracine/SubLocalizer")
                .header("X-Title", "SubLocalizer");
        }

        let response = pedido.send().await.map_err(|e| {
            if e.is_timeout() || e.is_connect() {
                CallError::Transient(format!("rede indisponível: {e}"))
            } else {
                CallError::Transient(e.to_string())
            }
        })?;

        let status = response.status().as_u16();
        self.guardar_cota(response.headers());
        // O Groq manda a espera no cabecalho, nao no corpo; sem ler daqui, o app chutaria
        // um backoff curto e voltaria a bater na mesma parede gastando cota.
        let espera_pedida = ler_retry_after(response.headers());

        let body = response
            .text()
            .await
            .map_err(|e| CallError::Transient(format!("resposta ilegível: {e}")))?;

        match status {
            200 => parse_success(&body, batch),
            429 => {
                let mensagem = extract_api_message(&body, 429);
                if e_grande_demais(&mensagem) {
                    // Nao adianta esperar: o lote precisa encolher. E, de quebra, a
                    // mensagem revela o teto real do modelo.
                    if let Some(teto) = ler_limite_da_mensagem(&mensagem) {
                        if let Ok(mut guardado) = self.teto_de_saida.lock() {
                            *guardado = Some(teto);
                        }
                    }
                    return Err(CallError::TooLong);
                }
                Err(classify_rate_limit(&body, espera_pedida))
            }
            400 | 422 => {
                let mensagem = extract_api_message(&body, status);
                // Antes de culpar um campo do payload: a recusa pode ser pela resposta
                // nao ter cabido. Tirar campo nao resolveria isso, encolher o lote sim.
                if e_grande_demais(&mensagem) {
                    if let Some(teto) = ler_limite_da_mensagem(&mensagem) {
                        if let Ok(mut guardado) = self.teto_de_saida.lock() {
                            *guardado = Some(teto);
                        }
                    }
                    return Err(CallError::TooLong);
                }
                let nivel = self.degradacao.load(Ordering::Relaxed);
                if nivel < NIVEIS_DE_DEGRADACAO.len() as u8 {
                    self.degradacao.store(nivel + 1, Ordering::Relaxed);
                    return Err(CallError::Transient(format!(
                        "\"{}\" recusou a requisição ({mensagem}); repetindo sem {}",
                        self.model(),
                        NIVEIS_DE_DEGRADACAO[nivel as usize]
                    )));
                }
                Err(CallError::Fatal(mensagem))
            }
            401 => Err(CallError::Fatal(format!(
                "a chave do {} foi recusada. Confira-a nas configurações.",
                self.kind.label()
            ))),
            402 => Err(CallError::DailyLimit),
            403 => Err(CallError::Fatal(extract_api_message(&body, status))),
            404 => Err(CallError::ModelNotFound(self.model())),
            503 => Err(CallError::Overloaded),
            500..=599 => Err(CallError::Transient(format!(
                "erro {status} no servidor do {}",
                self.kind.label()
            ))),
            outro => Err(CallError::Transient(extract_api_message(&body, outro))),
        }
    }

    fn build_payload(&self, batch: &Batch, glossary: &[GlossaryEntry]) -> Value {
        let linhas: Vec<Value> = batch
            .items
            .iter()
            .map(|item| json!({ "id": item.local_id, "text": item.text }))
            .collect();

        let mut instrucao = self.system_prompt.clone();
        if !glossary.is_empty() {
            instrucao.push_str("\n\n## Glossário já estabelecido nesta obra (respeite exatamente)\n");
            for entry in glossary {
                instrucao.push_str(&format!("- {} → {}\n", entry.source, entry.target));
            }
        }
        // Sem `responseSchema` como no Gemini, o formato precisa estar escrito no prompt.
        instrucao.push_str(
            "\n\n## Formato exato da resposta\n\
             Responda apenas com este objeto JSON, sem crases e sem texto em volta:\n\
             {\"translations\":[{\"id\":1,\"text\":\"...\"}],\"glossary\":[{\"source\":\"...\",\"target\":\"...\"}]}\n",
        );

        let mut cabecalho = String::from(
            "Localize para português brasileiro as falas abaixo, seguindo todas as regras. \
             Responda em JSON.",
        );
        if !self.source_lang_hint.is_empty() {
            cabecalho.push_str(&format!(
                "\nIdioma predominante da obra: {}. Ainda assim, traduza falas em qualquer outro idioma que apareça.",
                self.source_lang_hint
            ));
        }

        let nivel = self.degradacao.load(Ordering::Relaxed);
        let mut payload = json!({
            "model": self.model(),
            "messages": [
                { "role": "system", "content": instrucao },
                {
                    "role": "user",
                    "content": format!(
                        "{cabecalho}\n\n{}",
                        serde_json::to_string(&json!({ "lines": linhas })).unwrap_or_default()
                    ),
                },
            ],
        });

        if nivel < 1 {
            payload["max_tokens"] = json!(teto_da_resposta(batch, self.teto_do_modelo()));
        }
        // LM Studio não aceita response_format "json_object" (apenas "json_schema" ou "text");
        // o formato já está no prompt do sistema e o parser lida com a resposta normalmente.
        if self.kind != ProviderKind::LmStudio && nivel < 2 {
            payload["response_format"] = json!({ "type": "json_object" });
        }
        if nivel < 3 {
            payload["temperature"] = json!(0.35);
        }
        payload
    }

    /// Guarda o que os cabeçalhos disseram sobre a cota do dia.
    ///
    /// O Groq manda isso em toda resposta; o OpenRouter só manda quando recusa. Cabeçalho
    /// ausente não apaga o que já se sabia — só não atualiza.
    fn guardar_cota(&self, headers: &reqwest::header::HeaderMap) {
        let ler = |nomes: &[&str]| -> Option<u32> {
            nomes.iter().find_map(|nome| {
                headers
                    .get(*nome)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .map(|v| v.max(0.0) as u32)
            })
        };

        let limite = ler(&["x-ratelimit-limit-requests", "x-ratelimit-limit"]);
        let restante = ler(&["x-ratelimit-remaining-requests", "x-ratelimit-remaining"]);

        if limite.is_none() && restante.is_none() {
            return;
        }
        if let Ok(mut cota) = self.ultima_cota.lock() {
            if limite.is_some() {
                cota.limit = limite;
            }
            if restante.is_some() {
                cota.remaining = restante;
            }
        }
    }
}

/// Preço por token declarado pelo provedor, quando ele declara.
fn preco(m: &Value, campo: &str) -> Option<f64> {
    m["pricing"][campo]
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .or_else(|| m["pricing"][campo].as_f64())
}

/// O modelo é gratuito?
///
/// O OpenRouter publica o preço por token de cada modelo — isso é verdade declarada pela
/// API, não palpite pelo nome, então é o que vale. O nome só decide quando o preço não
/// vem, como no OpenCode Zen, cuja listagem devolve apenas o id.
fn e_gratuito(m: &Value, id: &str) -> bool {
    match (preco(m, "prompt"), preco(m, "completion")) {
        (Some(entrada), Some(saida)) => entrada <= 0.0 && saida <= 0.0,
        _ => model_rank::marcado_como_gratuito(id),
    }
}

/// O modelo recebe texto e devolve texto?
///
/// Outro metadado declarado: `input_modalities` e `output_modalities` dizem de verdade se
/// o modelo gera imagem, áudio ou texto. Onde o provedor não declara (o Groq não declara),
/// os campos faltam e a decisão volta para a heurística de nome — por isso a ausência
/// nunca descarta ninguém.
fn aceita_e_devolve_texto(m: &Value) -> bool {
    let tem_texto = |campo: &str| {
        m["architecture"][campo]
            .as_array()
            .map(|modalidades| modalidades.iter().any(|v| v.as_str() == Some("text")))
    };
    tem_texto("input_modalities").unwrap_or(true) && tem_texto("output_modalities").unwrap_or(true)
}

fn parse_success(body: &str, batch: &Batch) -> std::result::Result<TranslationResult, CallError> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| CallError::Transient(format!("resposta não é JSON: {e}")))?;

    // Alguns provedores devolvem 200 com o erro no corpo.
    if let Some(erro) = parsed["error"]["message"].as_str() {
        return Err(CallError::Transient(erro.to_string()));
    }

    let escolha = parsed["choices"]
        .get(0)
        .ok_or_else(|| CallError::Transient("a API não devolveu nenhuma resposta".to_string()))?;

    if escolha["finish_reason"].as_str() == Some("length") {
        return Err(CallError::TooLong);
    }

    let texto = escolha["message"]["content"].as_str().unwrap_or_default();
    if texto.trim().is_empty() {
        return Err(CallError::Transient("a API devolveu uma resposta vazia".to_string()));
    }

    crate::gemini_client::parse_model_answer(texto, batch)
}

/// Separa "estourei a cota do minuto" de "estourei a cota do dia".
///
/// O Groq diz em texto qual limite foi ("requests per day", "tokens per minute"); o
/// OpenRouter usa 429 para o teto diário dos modelos gratuitos. Na dúvida, tratar como
/// limite de minuto é o mais seguro: o custo de errar é esperar um pouco, e não abandonar
/// um provedor que ainda tinha cota.
/// A mensagem que o provedor deu para o limite, encurtada para caber numa linha de log.
///
/// Vale ouro no diagnostico: e ela que diz se o teto atingido foi de requisicoes ou de
/// tokens, por minuto ou por dia, e com quais numeros.
fn motivo_do_limite(body: &str) -> String {
    let mensagem = extract_api_message(body, 429);
    mensagem.chars().take(220).collect()
}

/// Espera pedida pelo provedor no cabecalho `retry-after`, em segundos.
fn ler_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<f64>().ok())
        .map(|s| Duration::from_secs_f64(s.clamp(0.0, 3600.0)))
}

fn classify_rate_limit(body: &str, espera_do_cabecalho: Option<Duration>) -> CallError {
    let texto = body.to_lowercase();
    let diario = ["per day", "per-day", "rpd", "daily", "free-models-per-day"]
        .iter()
        .any(|marca| texto.contains(marca));

    if diario {
        return CallError::DailyLimit;
    }

    // O cabecalho e a fonte mais confiavel; o corpo entra quando ele nao vem.
    let espera = espera_do_cabecalho.or_else(|| serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v["error"]["metadata"]["retry_after"]
                .as_f64()
                .or_else(|| v["error"]["retry_after"].as_f64())
        })
        .map(|s| Duration::from_secs_f64(s.clamp(0.0, 3600.0))));

    CallError::RateLimited { retry_after: espera, detail: Some(motivo_do_limite(body)) }
}

fn extract_api_message(body: &str, status: u16) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .map(str::to_string)
        })
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| format!("HTTP {status}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batcher::BatchItem;

    fn lote() -> Batch {
        Batch {
            index: 0,
            items: vec![
                BatchItem { event_id: 0, local_id: 1, text: "Hello".into(), tags: vec![] },
                BatchItem { event_id: 1, local_id: 2, text: "World".into(), tags: vec![] },
            ],
        }
    }

    fn resposta(texto: &str) -> String {
        json!({ "choices": [{ "message": { "content": texto }, "finish_reason": "stop" }] })
            .to_string()
    }

    fn cliente(nivel: u8) -> OpenAiClient {
        OpenAiClient::new(
            ProviderKind::Groq,
            ClientSettings {
                api_key: "chave".into(),
                model: "llama-3.3-70b".into(),
                system_prompt: "prompt".into(),
                source_lang_hint: String::new(),
                degradation: nivel,
                exhausted_models: Vec::new(),
                base_url: ProviderKind::Groq.base_url().to_string(),
            },
        )
        .expect("cliente")
    }

    #[test]
    fn preco_zero_e_o_que_define_gratuito() {
        let gratis = json!({ "pricing": { "prompt": "0", "completion": "0" } });
        assert!(e_gratuito(&gratis, "qualquer/modelo"));

        let pago = json!({ "pricing": { "prompt": "0.0000002", "completion": "0.0000008" } });
        assert!(!e_gratuito(&pago, "qualquer/modelo"));

        // Um nome terminado em ":free" não salva um modelo que a API diz ser cobrado.
        assert!(!e_gratuito(&pago, "algum/modelo:free"));
    }

    #[test]
    fn sem_preco_o_nome_decide_e_a_regua_e_apertada() {
        // O OpenCode Zen lista só o id; os gratuitos dele trazem "free" no nome.
        let sem_metadado = json!({ "id": "x" });
        assert!(e_gratuito(&sem_metadado, "mimo-v2.5-free"));
        assert!(e_gratuito(&sem_metadado, "nemotron-3-ultra-free"));
        // O MiniMax do Zen é cobrado; não pode passar por engano.
        assert!(!e_gratuito(&sem_metadado, "minimax-m2.5"));
    }

    #[test]
    fn sem_preco_declarado_vale_o_sufixo() {
        let sem_metadado = json!({ "id": "x" });
        assert!(e_gratuito(&sem_metadado, "algum/modelo:free"));
        assert!(!e_gratuito(&sem_metadado, "algum/modelo"));
    }

    #[test]
    fn modalidade_declarada_descarta_quem_nao_devolve_texto() {
        let texto = json!({
            "architecture": { "input_modalities": ["text"], "output_modalities": ["text"] }
        });
        assert!(aceita_e_devolve_texto(&texto));

        let gera_imagem = json!({
            "architecture": { "input_modalities": ["text"], "output_modalities": ["image"] }
        });
        assert!(!aceita_e_devolve_texto(&gera_imagem));

        // Multimodal que também devolve texto continua servindo.
        let multimodal = json!({
            "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] }
        });
        assert!(aceita_e_devolve_texto(&multimodal));
    }

    #[test]
    fn provedor_que_nao_declara_modalidade_nao_perde_modelo() {
        // O Groq não manda `architecture`; a decisão volta para a heurística de nome.
        assert!(aceita_e_devolve_texto(&json!({ "id": "llama-3.3-70b" })));
    }

    #[test]
    fn le_traducoes_da_resposta() {
        let body = resposta(r#"{"translations":[{"id":1,"text":"Olá"},{"id":2,"text":"Mundo"}]}"#);
        let r = parse_success(&body, &lote()).expect("resposta válida");
        assert_eq!(r.translations.get(&1).map(String::as_str), Some("Olá"));
        assert_eq!(r.translations.len(), 2);
    }

    #[test]
    fn resposta_truncada_pede_divisao_do_lote() {
        let body = json!({
            "choices": [{ "message": { "content": "{" }, "finish_reason": "length" }]
        })
        .to_string();
        assert!(matches!(parse_success(&body, &lote()), Err(CallError::TooLong)));
    }

    #[test]
    fn teto_da_resposta_acompanha_o_tamanho_do_lote() {
        // Um numero grande fixo estouraria o limite de tokens POR MINUTO do Groq, que
        // reserva o `max_tokens` pedido — foi o que aconteceu na pratica com 8000.
        let curto = teto_da_resposta(&lote(), None);
        assert!(curto >= 300 && curto < 500, "lote minusculo fica perto do piso, veio {curto}");

        let grande = Batch {
            index: 0,
            items: (1..=60)
                .map(|i| BatchItem {
                    event_id: i,
                    local_id: i,
                    text: "a".repeat(80),
                    tags: vec![],
                })
                .collect(),
        };
        let teto = teto_da_resposta(&grande, None);
        assert!(teto > 2500, "precisa caber texto E moldura JSON de 60 falas, veio {teto}");
        assert!(teto <= 8000, "e nao pode ser grande a ponto de estourar o TPM");
    }

    #[test]
    fn respeita_o_teto_que_o_provedor_revelou() {
        let grande = Batch {
            index: 0,
            items: (1..=60)
                .map(|i| BatchItem { event_id: i, local_id: i, text: "a".repeat(80), tags: vec![] })
                .collect(),
        };
        // Sem saber do teto, pede o que acha necessario.
        assert!(teto_da_resposta(&grande, None) > 2000);
        // Sabendo que o modelo so aceita 1000 de saida por minuto, pede abaixo disso.
        let com_teto = teto_da_resposta(&grande, Some(1000));
        assert!(com_teto < 1000, "precisa ficar abaixo do teto, veio {com_teto}");
        assert!(com_teto >= 800, "mas sem desperdicar o que cabe, veio {com_teto}");
    }

    #[test]
    fn separa_grande_demais_de_congestionamento() {
        // "Grande demais" nunca passa com espera; congestionamento passa.
        assert!(e_grande_demais(
            "Request too large for model `x` on output tokens per minute (OTPM): Limit 1000, Requested 1390"
        ));
        // No modo JSON, resposta cortada chega disfarcada de JSON invalido.
        assert!(e_grande_demais(
            "Failed to validate JSON. Please adjust your prompt. See 'failed_generation' for more details."
        ));
        assert!(!e_grande_demais("Rate limit reached for model `x` on tokens per minute (TPM)"));
        assert!(!e_grande_demais("Unknown parameter: thinking_config"));
    }

    #[test]
    fn le_o_teto_declarado_na_recusa() {
        assert_eq!(
            ler_limite_da_mensagem("on output tokens per minute (OTPM): Limit 1000, Requested 1390"),
            Some(1000)
        );
        assert_eq!(ler_limite_da_mensagem("sem numero nenhum"), None);
    }

    #[test]
    fn cabecalho_retry_after_vence_o_chute_do_app() {
        let body = json!({ "error": { "message": "Rate limit reached for tokens per minute" } })
            .to_string();
        match classify_rate_limit(&body, Some(Duration::from_secs(47))) {
            CallError::RateLimited { retry_after, .. } => {
                assert_eq!(retry_after, Some(Duration::from_secs(47)));
            }
            outro => panic!("esperava RateLimited, veio {outro:?}"),
        }
    }

    #[test]
    fn erro_no_corpo_de_um_200_nao_passa_batido() {
        let body = json!({ "error": { "message": "modelo indisponível" } }).to_string();
        assert!(matches!(parse_success(&body, &lote()), Err(CallError::Transient(_))));
    }

    #[test]
    fn reconhece_limite_diario_pelo_texto() {
        let body = json!({
            "error": { "message": "Rate limit reached: requests per day (RPD) exceeded" }
        })
        .to_string();
        assert!(matches!(classify_rate_limit(&body, None), CallError::DailyLimit));
    }

    #[test]
    fn limite_de_minuto_nao_e_confundido_com_o_do_dia() {
        let body = json!({
            "error": { "message": "Rate limit reached for tokens per minute (TPM)" }
        })
        .to_string();
        assert!(matches!(classify_rate_limit(&body, None), CallError::RateLimited { .. }));
    }

    #[test]
    fn cada_nivel_de_degradacao_tira_um_campo() {
        let completo = cliente(0).build_payload(&lote(), &[]);
        assert!(completo["max_tokens"].is_number());
        assert_eq!(completo["response_format"]["type"], "json_object");
        assert!(completo["temperature"].is_number());

        let sem_teto = cliente(1).build_payload(&lote(), &[]);
        assert!(sem_teto["max_tokens"].is_null());
        assert_eq!(sem_teto["response_format"]["type"], "json_object");

        let sem_json = cliente(2).build_payload(&lote(), &[]);
        assert!(sem_json["response_format"].is_null());
        assert!(sem_json["temperature"].is_number());

        let minimo = cliente(3).build_payload(&lote(), &[]);
        assert!(minimo["temperature"].is_null());
        // O que nunca sai: modelo e mensagens.
        assert_eq!(minimo["model"], "llama-3.3-70b");
        assert!(minimo["messages"][1]["content"].is_string());
    }

    #[test]
    fn o_formato_esperado_vai_escrito_no_prompt() {
        // Sem `responseSchema`, é o prompt que segura o formato da resposta.
        let payload = cliente(0).build_payload(&lote(), &[]);
        let sistema = payload["messages"][0]["content"].as_str().unwrap_or_default();
        assert!(sistema.contains("\"translations\""));
        assert!(sistema.contains("\"glossary\""));
    }
}
