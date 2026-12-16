// src-tauri/src/commands.rs
// Superfície exposta ao frontend. Nada de lógica aqui: cada comando só valida o básico,
// chama o módulo certo e devolve um tipo serializável.
//
// Todos os comandos são `async` de propósito. Um comando síncrono roda na thread do laço
// de eventos da janela: leitura de arquivo grande trava a interface, e — pior — um pânico
// ali derruba o processo inteiro, com a janela sumindo sem mensagem nenhuma. Sendo
// `async`, o trabalho acontece no runtime e o pior caso vira um erro na tela.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, State};

use crate::config::{self, AppConfig};
use crate::error::{Result, SubLocError};
use crate::provider::{ModelInfo, Provider, ProviderKind, ProviderProfile};
use crate::providers::{self, ProviderList};
use crate::usage::{self, ProfileUsage};
use crate::pipeline::{self, Opened, SubtitleInfo, TranslationSummary};

/// Um provedor configurado, com o que ja foi gasto dele hoje.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    #[serde(flatten)]
    pub profile: ProviderProfile,
    pub usage: ProfileUsage,
}

/// Descricao de um servico suportado, para a tela de configuracao.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderKindInfo {
    pub kind: ProviderKind,
    pub label: String,
    pub console_url: String,
    pub quota_hint: String,
}

/// Estado compartilhado do app. Só uma tradução roda por vez — a cota gratuita não
/// comporta duas, e rodar em paralelo só aumentaria a chance de bater no limite.
#[derive(Default)]
pub struct AppState {
    pub running: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
}

/// Libera a trava de "tradução em andamento" ao sair do escopo, aconteça o que acontecer.
///
/// Sem isto, um pânico no meio do pipeline deixaria a trava presa e o app recusaria
/// qualquer tradução seguinte até ser reiniciado.
struct TravaDeExecucao(Arc<AtomicBool>);

impl Drop for TravaDeExecucao {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn load_config(app: AppHandle) -> Result<AppConfig> {
    config::load_config(&app)
}

#[tauri::command]
pub async fn save_config(app: AppHandle, config: AppConfig) -> Result<AppConfig> {
    let config = config.sanitized();
    config::save_config(&app, &config)?;
    Ok(config)
}

/// Onde ficam `config.json`, os checkpoints, o `crash.log` e o override do prompt.
#[tauri::command]
pub async fn config_dir(app: AppHandle) -> Result<String> {
    Ok(config::data_dir(&app)?.to_string_lossy().to_string())
}

/// Modelos que uma chave aceita, em qualquer um dos provedores.
/// `base_url` \u00e9 usado pelo LM Studio (servidor local); os demais usam a URL padr\u00e3o do kind.
#[tauri::command]
pub async fn list_provider_models(
    kind: ProviderKind,
    api_key: String,
    base_url: Option<String>,
) -> Result<Vec<ModelInfo>> {
    let url = base_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| kind.base_url())
        .trim_end_matches('/')
        .to_owned();
    Provider::list_models(kind, &api_key, &url).await
}

/// Os servicos que o app sabe usar, com onde pegar a chave e o que esperar de cota.
#[tauri::command]
pub async fn list_provider_kinds() -> Vec<ProviderKindInfo> {
    ProviderKind::TODOS
        .iter()
        .map(|kind| ProviderKindInfo {
            kind: *kind,
            label: kind.label().to_string(),
            console_url: kind.console_url().to_string(),
            quota_hint: kind.quota_hint().to_string(),
        })
        .collect()
}

/// Lista de provedores do usuario, cada um com o consumo de hoje.
#[tauri::command]
pub async fn load_providers(app: AppHandle) -> Result<Vec<ProviderStatus>> {
    let cfg = config::load_config(&app)?;
    let lista = providers::load(&app, &cfg);
    let consumo = usage::load(&app);

    Ok(lista
        .profiles
        .into_iter()
        .map(|profile| ProviderStatus { usage: consumo.do_perfil(&profile.id), profile })
        .collect())
}

#[tauri::command]
pub async fn save_providers(app: AppHandle, profiles: Vec<ProviderProfile>) -> Result<Vec<ProviderStatus>> {
    providers::save(&app, &ProviderList { profiles })?;
    load_providers(app).await
}

/// Zera a marca de "esgotado hoje" de um perfil, para o usuario poder tentar de novo
/// quando souber que a cota do provedor virou antes da meia-noite dele.
#[tauri::command]
pub async fn reset_provider_usage(app: AppHandle, profile_id: String) -> Result<Vec<ProviderStatus>> {
    usage::clear(&app, &profile_id);
    load_providers(app).await
}

/// Abre o que o usuário arrastou: uma legenda, ou um `.zip`/`.rar`/`.7z` com legendas
/// dentro. Havendo mais de uma no pacote, devolve a lista para a tela perguntar qual.
#[tauri::command]
pub async fn open_subtitle(app: AppHandle, path: String) -> Result<Opened> {
    pipeline::open(&app, &path)
}

/// Abre uma das legendas já extraídas de um compactado.
#[tauri::command]
pub async fn open_archive_entry(
    app: AppHandle,
    archive: String,
    path: String,
) -> Result<SubtitleInfo> {
    pipeline::inspect(&app, &path, Some(&archive))
}

#[tauri::command]
pub async fn discard_checkpoint(app: AppHandle, path: String) -> Result<()> {
    pipeline::discard_checkpoint(&app, &path)
}

#[tauri::command]
pub async fn translate_subtitle(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    output_path: Option<String>,
    resume: bool,
) -> Result<TranslationSummary> {
    if state.running.swap(true, Ordering::SeqCst) {
        return Err(SubLocError::AlreadyRunning);
    }
    let _trava = TravaDeExecucao(state.running.clone());
    let cancel = state.cancel.clone();

    pipeline::run(app, cancel, path, output_path, resume).await
}

#[tauri::command]
pub async fn cancel_translation(state: State<'_, AppState>) -> Result<()> {
    state.cancel.store(true, Ordering::SeqCst);
    Ok(())
}

/// Abre o gerenciador de arquivos com o arquivo gerado já selecionado.
#[tauri::command]
pub async fn reveal_file(path: String) -> Result<()> {
    let path = PathBuf::from(&path);
    if !path.exists() {
        return Err(SubLocError::Io(format!("{} não existe", path.display())));
    }
    tauri_plugin_opener::reveal_item_in_dir(&path)
        .map_err(|e| SubLocError::Io(format!("não consegui abrir a pasta: {e}")))
}
