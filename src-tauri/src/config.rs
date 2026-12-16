// src-tauri/src/config.rs
// Constantes do pipeline e configuração persistida do usuário.
//
// IMPORTANTE: o nome do modelo do Gemini aparece em UM lugar só (DEFAULT_MODEL).
// O Google troca esses nomes com frequência — a UI permite escolher outro modelo
// da lista devolvida pela própria API, e o valor escolhido fica salvo aqui.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::error::Result;

/// Modelo padrão: sempre um "Flash" (cota gratuita generosa, qualidade suficiente
/// para legenda). Nunca um "Pro" — a cota gratuita dele é pequena demais.
pub const DEFAULT_MODEL: &str = "gemini-2.5-flash";

/// Raiz da API REST do Gemini (Google AI Studio / camada gratuita).
pub const API_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Prompt de sistema embutido no binário em tempo de compilação.
/// O arquivo `prompts/system_prompt.md` continua sendo a fonte de verdade: dá para
/// iterar nele e recompilar, ou sobrescrever em tempo de execução criando um
/// `system_prompt.md` na pasta de dados do app (ver `system_prompt()`).
pub const EMBEDDED_SYSTEM_PROMPT: &str = include_str!("../../prompts/system_prompt.md");

/// Nome do arquivo de configuração na pasta de dados do app.
pub const CONFIG_FILE: &str = "config.json";

/// Nome do arquivo de override do prompt na pasta de dados do app.
pub const PROMPT_OVERRIDE_FILE: &str = "system_prompt.md";

/// Onde fica anotado o que cada modelo aceita na requisicao.
pub const MODEL_QUIRKS_FILE: &str = "model_quirks.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    /// Chave da API do Gemini. Fica só no disco local do usuário, nunca no código.
    pub api_key: String,
    /// Modelo usado nas chamadas.
    pub model: String,
    /// Quantidade máxima de falas por lote.
    pub batch_size: usize,
    /// Teto de segurança de tokens estimados por lote (heurística: caracteres / 4).
    pub max_tokens_per_batch: usize,
    /// Pausa entre chamadas consecutivas, em milissegundos (evita estourar o limite/minuto).
    pub delay_ms: u64,
    /// Tentativas por lote antes de dividi-lo ou desistir dele.
    pub max_retries: u32,
    /// Manter um glossário dinâmico entre lotes (consistência de nomes e termos).
    pub use_glossary: bool,
    /// Escrever `.srt` com BOM (alguns players antigos preferem). Padrão: sem BOM.
    pub write_bom: bool,
    /// Sufixo do arquivo de saída: `<nome>.pt-br.<ext>`.
    pub output_suffix: String,
    /// Dica opcional de idioma de origem repassada ao modelo (vazio = detecção automática).
    pub source_lang_hint: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            model: DEFAULT_MODEL.to_string(),
            batch_size: 60,
            max_tokens_per_batch: 2600,
            delay_ms: 6000,
            max_retries: 6,
            use_glossary: true,
            write_bom: false,
            output_suffix: "pt-br".to_string(),
            source_lang_hint: String::new(),
        }
    }
}

impl AppConfig {
    /// Corrige valores fora de faixa (config editada na mão, versão antiga do arquivo etc.).
    pub fn sanitized(mut self) -> Self {
        let default = Self::default();
        self.model = self.model.trim().to_string();
        if self.model.is_empty() {
            self.model = default.model;
        }
        self.batch_size = self.batch_size.clamp(5, 200);
        self.max_tokens_per_batch = self.max_tokens_per_batch.clamp(400, 30_000);
        self.delay_ms = self.delay_ms.min(120_000);
        self.max_retries = self.max_retries.clamp(1, 12);
        self.output_suffix = {
            let s = self.output_suffix.trim().trim_matches('.').to_string();
            if s.is_empty() { default.output_suffix } else { s }
        };
        self
    }
}

/// Pasta de dados do app, criada se ainda não existir.
pub fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf> {
    use tauri::Manager;
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| crate::error::SubLocError::Io(format!("pasta de dados indisponível: {e}")))?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn load_config(app: &tauri::AppHandle) -> Result<AppConfig> {
    let path = data_dir(app)?.join(CONFIG_FILE);
    if !path.exists() {
        return Ok(AppConfig::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    // Config corrompida não pode impedir o app de abrir — cai no padrão.
    Ok(serde_json::from_str::<AppConfig>(&raw).unwrap_or_default().sanitized())
}

pub fn save_config(app: &tauri::AppHandle, config: &AppConfig) -> Result<()> {
    let path = data_dir(app)?.join(CONFIG_FILE);
    std::fs::write(&path, serde_json::to_vec_pretty(config)?)?;
    Ok(())
}

/// Nivel de degradacao ja conhecido para este modelo (ver `NIVEIS_DE_DEGRADACAO`).
///
/// Sem isto, toda execucao gasta uma requisicao — e uma espera — para redescobrir que
/// aquele modelo recusa algum campo do payload. Com limite diario de requisicoes, essa
/// requisicao perdida sai do bolso do usuario.
///
/// Fica num arquivo proprio, e nao no `config.json`: isto e coisa aprendida pelo app,
/// nao ajuste do usuario, e a tela de configuracoes reescreve o `config.json` inteiro.
pub fn load_model_quirk(app: &tauri::AppHandle, model: &str) -> u8 {
    let Ok(dir) = data_dir(app) else { return 0 };
    std::fs::read_to_string(dir.join(MODEL_QUIRKS_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, u8>>(&raw).ok())
        .and_then(|mapa| mapa.get(model).copied())
        .unwrap_or(0)
}

/// Anota o nivel que funcionou para este modelo. Falhar aqui nao pode atrapalhar a
/// traducao em andamento — no pior caso o app redescobre na proxima vez.
pub fn save_model_quirk(app: &tauri::AppHandle, model: &str, nivel: u8) {
    let Ok(dir) = data_dir(app) else { return };
    let caminho = dir.join(MODEL_QUIRKS_FILE);

    let mut mapa: BTreeMap<String, u8> = std::fs::read_to_string(&caminho)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    mapa.insert(model.to_string(), nivel);

    if let Ok(json) = serde_json::to_vec_pretty(&mapa) {
        let _ = std::fs::write(caminho, json);
    }
}

/// Prompt de sistema em uso: override do usuário, se existir; senão o embutido.
pub fn system_prompt(app: &tauri::AppHandle) -> String {
    if let Ok(dir) = data_dir(app) {
        let override_path = dir.join(PROMPT_OVERRIDE_FILE);
        if let Ok(text) = std::fs::read_to_string(&override_path) {
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    EMBEDDED_SYSTEM_PROMPT.to_string()
}
