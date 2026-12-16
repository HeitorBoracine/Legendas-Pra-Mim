// src-tauri/src/error.rs
// Tipo de erro único do app. Tudo que pode falhar no pipeline vira um `SubLocError`,
// que é serializável para o frontend (comandos Tauri exigem `Serialize` no erro).

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum SubLocError {
    #[error("Não consegui ler o arquivo: {0}")]
    Io(String),

    #[error("Formato de legenda não suportado: {0}. Use .srt, .ass, .ssa ou .vtt.")]
    UnsupportedFormat(String),

    #[error("{0}")]
    Archive(String),

    #[error("Nenhuma legenda encontrada dentro de {0}.")]
    NoSubtitleInArchive(String),

    #[error("Arquivo de legenda inválido: {0}")]
    InvalidSubtitle(String),

    #[error("Nenhuma fala encontrada no arquivo — ele está vazio ou não é uma legenda válida.")]
    EmptySubtitle,

    #[error("Chave de API do Gemini não configurada. Abra as configurações e cole a sua chave.")]
    MissingApiKey,

    #[error("Falha na comunicação com a API do Gemini: {0}")]
    Network(String),

    #[error("A API do Gemini recusou a requisição: {0}")]
    Api(String),

    #[error("Limite diário gratuito da API do Gemini atingido. O progresso foi salvo — retome mais tarde.")]
    DailyLimit,

    #[error("Tradução cancelada.")]
    Cancelled,

    #[error("Já existe uma tradução em andamento.")]
    AlreadyRunning,

    #[error("{0}")]
    Other(String),
}

impl SubLocError {
    /// Código estável para o frontend decidir o que mostrar (sem depender do texto).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "io",
            Self::UnsupportedFormat(_) => "unsupported_format",
            Self::Archive(_) => "archive",
            Self::NoSubtitleInArchive(_) => "no_subtitle_in_archive",
            Self::InvalidSubtitle(_) => "invalid_subtitle",
            Self::EmptySubtitle => "empty_subtitle",
            Self::MissingApiKey => "missing_api_key",
            Self::Network(_) => "network",
            Self::Api(_) => "api",
            Self::DailyLimit => "daily_limit",
            Self::Cancelled => "cancelled",
            Self::AlreadyRunning => "already_running",
            Self::Other(_) => "other",
        }
    }
}

impl From<std::io::Error> for SubLocError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<serde_json::Error> for SubLocError {
    fn from(e: serde_json::Error) -> Self {
        Self::Other(format!("JSON inválido: {e}"))
    }
}

/// Forma serializada que chega no `catch` do lado TypeScript.
#[derive(Serialize)]
pub struct SerializedError {
    pub code: String,
    pub message: String,
}

impl Serialize for SubLocError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        SerializedError { code: self.code().to_string(), message: self.to_string() }.serialize(s)
    }
}

pub type Result<T> = std::result::Result<T, SubLocError>;
