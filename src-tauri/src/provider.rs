// src-tauri/src/provider.rs
// Abstração de "quem traduz o lote".
//
// A cota gratuita de um provedor só dá para uma parte do trabalho de um dia. Para
// traduzir uma temporada inteira, o app precisa passar de um provedor para o outro
// quando o primeiro esgota — e o pipeline não pode saber nem se importar com qual está
// em uso no momento.
//
// São duas formas de API no mundo, não quatro: o Gemini tem a sua, e todo o resto
// (Groq, OpenRouter e qualquer outro que apareça) fala o dialeto da OpenAI. Por isso um
// `enum` de dois braços, e não um `trait` com objetos dinâmicos: menos cerimônia para o
// mesmo resultado, e acrescentar um provedor novo compatível com a OpenAI é acrescentar
// uma linha em `ProviderKind`, não um arquivo de código.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::batcher::Batch;
use crate::error::Result;
use crate::gemini_client::GeminiClient;
use crate::openai_client::OpenAiClient;

/// Por que uma tentativa falhou — e, portanto, o que dá para fazer a respeito.
#[derive(Debug)]
pub enum CallError {
    /// Limite por minuto. Esperar e repetir resolve.
    RateLimited { retry_after: Option<Duration>, detail: Option<String> },
    /// Cota do dia acabou neste provedor. Esperar não resolve; trocar de provedor sim.
    DailyLimit,
    /// Instabilidade, timeout, resposta truncada ou JSON malformado: repetir pode
    /// resolver; dividir o lote costuma resolver.
    Transient(String),
    /// A resposta veio cortada no meio: o lote é grande demais para o teto de saída
    /// daquele modelo. Repetir do mesmo tamanho daria no mesmo — o que resolve é dividir.
    TooLong,
    /// O modelo está sobrecarregado no servidor do provedor. Não tem nada a ver com o
    /// nosso lote — dividir não adianta. O que adianta é esperar, trocar de modelo ou
    /// trocar de provedor; modelo recém-lançado vive assim.
    Overloaded,
    /// O modelo configurado não existe mais para esta chave. Provedores aposentam e
    /// renomeiam modelo com frequência, então isto não é erro do usuário: dá para
    /// perguntar à API quais existem hoje e seguir com um deles.
    ModelNotFound(String),
    /// Chave inválida, requisição malformada: repetir não adianta.
    Fatal(String),
}

impl CallError {
    pub fn message(&self) -> String {
        match self {
            Self::RateLimited { detail, .. } => detail
                .clone()
                .unwrap_or_else(|| "limite de requisições por minuto atingido".to_string()),
            Self::DailyLimit => "cota diária esgotada neste provedor".to_string(),
            Self::Overloaded => "o modelo está sobrecarregado no servidor do provedor".to_string(),
            Self::TooLong => "a resposta não coube no limite do modelo".to_string(),
            Self::ModelNotFound(nome) => format!("o modelo \"{nome}\" não existe mais"),
            Self::Transient(m) | Self::Fatal(m) => m.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GlossaryEntry {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Default)]
pub struct TranslationResult {
    /// `local_id` do lote → texto traduzido (ainda com os marcadores de tag).
    pub translations: HashMap<usize, String>,
    pub glossary: Vec<GlossaryEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub name: String,
    pub display_name: String,
    /// O app recomenda este modelo para traduzir legenda? A tela separa a lista por isto.
    pub recommended: bool,
}

/// O que o provedor contou sobre a cota na última resposta.
///
/// O Groq manda isso em cabeçalho a cada chamada, de graça. O Gemini não manda nada e só
/// revela o número quando recusa. Por isso os dois campos são opcionais: o app usa o que
/// conseguir e cai para a contagem local quando não vem nada.
#[derive(Debug, Clone, Copy, Default)]
pub struct QuotaInfo {
    pub limit: Option<u32>,
    pub remaining: Option<u32>,
}

impl QuotaInfo {
    pub fn is_empty(&self) -> bool {
        self.limit.is_none() && self.remaining.is_none()
    }
}

/// Qual serviço está do outro lado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    Gemini,
    Groq,
    OpenRouter,
    OpenCodeZen,
    /// LM Studio rodando localmente, usando API compatível com OpenAI.
    LmStudio,
}

impl ProviderKind {
    pub const TODOS: [ProviderKind; 5] =
        [Self::Gemini, Self::Groq, Self::OpenRouter, Self::OpenCodeZen, Self::LmStudio];

    pub fn label(&self) -> &'static str {
        match self {
            Self::Gemini => "Google Gemini",
            Self::Groq => "Groq",
            Self::OpenRouter => "OpenRouter",
            Self::OpenCodeZen => "OpenCode Zen",
            Self::LmStudio => "LM Studio (local)",
        }
    }

    /// Raiz da API padrão. Para o LM Studio use o campo `base_url` do perfil em vez disto.
    pub fn base_url(&self) -> &'static str {
        match self {
            Self::Gemini => crate::config::API_BASE,
            Self::Groq => "https://api.groq.com/openai/v1",
            Self::OpenRouter => "https://openrouter.ai/api/v1",
            Self::OpenCodeZen => "https://opencode.ai/zen/v1",
            // Padrão do LM Studio; o perfil pode ter uma URL diferente.
            Self::LmStudio => "http://localhost:1234/v1",
        }
    }

    /// Onde o usuário gera a chave gratuita deste provedor.
    pub fn console_url(&self) -> &'static str {
        match self {
            Self::Gemini => "https://aistudio.google.com/apikey",
            Self::Groq => "https://console.groq.com/keys",
            Self::OpenRouter => "https://openrouter.ai/settings/keys",
            Self::OpenCodeZen => "https://opencode.ai/docs/zen/",
            Self::LmStudio => "https://lmstudio.ai",
        }
    }

    /// Dica mostrada na tela, para o usuário saber o que esperar de cota.
    pub fn quota_hint(&self) -> &'static str {
        match self {
            Self::Gemini => "Cota diária varia por modelo e não é publicada; o app descobre ao esbarrar nela.",
            Self::Groq => "Cota diária depende do modelo (de 100 a 14.400 requisições). O Groq informa o saldo a cada resposta.",
            Self::OpenRouter => "Modelos \":free\" dão 50 requisições por dia (1.000 para quem já comprou créditos).",
            Self::OpenCodeZen => "É um serviço pago com alguns modelos gratuitos. A API dele não informa preço, então o app só lista os que se identificam como gratuitos pelo nome — os demais gastariam crédito seu.",
            Self::LmStudio => "Roda localmente no seu PC — sem cota, sem internet. Abra o LM Studio, carregue um modelo e clique em 'Start Server'.",
        }
    }

    fn e_compativel_com_openai(&self) -> bool {
        !matches!(self, Self::Gemini)
    }

    /// O LM Studio roda localmente e não precisa de chave de API.
    pub fn requer_api_key(&self) -> bool {
        !matches!(self, Self::LmStudio)
    }

    /// A cota diária deste provedor é contada por modelo, e não pela conta inteira?
    ///
    /// Faz toda a diferença no que fazer quando ela acaba. No Groq e no Gemini cada
    /// modelo tem o seu teto, então esgotar um deixa os outros intactos — trocar de
    /// provedor ali seria jogar fora a maior reserva disponível. Já no OpenRouter as 50
    /// requisições/dia são da conta e valem para todos os modelos gratuitos juntos:
    /// trocar de modelo não devolveria nada.
    ///
    /// O OpenCode Zen não documenta como conta. Fica no grupo "por modelo" porque errar
    /// desse lado custa algumas requisições perdidas, enquanto errar do outro custaria a
    /// cota inteira dos outros modelos.
    pub fn cota_por_modelo(&self) -> bool {
        !matches!(self, Self::OpenRouter)
    }

    /// O LM Studio não tem cota; o app não precisa rastrear nem rotacionar por esse motivo.
    pub fn tem_cota(&self) -> bool {
        !matches!(self, Self::LmStudio)
    }
}

/// Um provedor configurado pelo usuário: serviço + chave + modelo.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProfile {
    /// Identificador estável, usado para casar com o registro de consumo do dia.
    pub id: String,
    pub kind: ProviderKind,
    pub api_key: String,
    pub model: String,
    /// Desligado pelo usuário não é tentado, mesmo com cota sobrando.
    pub enabled: bool,
    /// URL base customizada (usado pelo LM Studio para apontar para o servidor local).
    /// Quando `None`, usa `kind.base_url()`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

impl ProviderProfile {
    pub fn novo(kind: ProviderKind, api_key: String, model: String) -> Self {
        Self {
            id: gerar_id(kind),
            kind,
            api_key: api_key.trim().to_string(),
            model,
            enabled: true,
            base_url: None,
        }
    }

    /// Nome curto para o log e para a tela.
    pub fn label(&self) -> String {
        format!("{} · {}", self.kind.label(), self.model)
    }

    /// URL base efectiva: usa a custom do perfil se houver, senão o padrão do kind.
    pub fn effective_base_url(&self) -> String {
        self.base_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.kind.base_url())
            .trim_end_matches('/')
            .to_string()
    }

    pub fn usavel(&self) -> bool {
        if !self.enabled || self.model.trim().is_empty() {
            return false;
        }
        // LM Studio não exige chave de API
        if !self.kind.requer_api_key() {
            return true;
        }
        !self.api_key.trim().is_empty()
    }
}

/// Id razoavelmente único sem puxar um gerador de UUID só para isto.
fn gerar_id(kind: ProviderKind) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let agora = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("{:?}-{agora:x}", kind).to_lowercase()
}

/// Tudo que um cliente precisa para montar uma requisição.
#[derive(Debug, Clone)]
pub struct ClientSettings {
    pub api_key: String,
    pub model: String,
    pub system_prompt: String,
    pub source_lang_hint: String,
    /// Quantos campos opcionais já se sabe que este modelo recusa.
    pub degradation: u8,
    /// Modelos deste provedor que já esgotaram a cota hoje — não serão tentados de novo.
    pub exhausted_models: Vec<String>,
    /// URL base efectiva já resolvida a partir do perfil.
    pub base_url: String,
}

/// O cliente em uso. Ver o comentário do topo do arquivo sobre `enum` em vez de `trait`.
pub enum Provider {
    Gemini(GeminiClient),
    OpenAi(OpenAiClient),
}

impl Provider {
    pub fn new(profile: &ProviderProfile, settings: ClientSettings) -> Result<Self> {
        if profile.kind.e_compativel_com_openai() {
            Ok(Self::OpenAi(OpenAiClient::new(profile.kind, settings)?))
        } else {
            Ok(Self::Gemini(GeminiClient::new(settings)?))
        }
    }

    pub async fn attempt(
        &self,
        batch: &Batch,
        glossary: &[GlossaryEntry],
    ) -> std::result::Result<TranslationResult, CallError> {
        match self {
            Self::Gemini(c) => c.attempt(batch, glossary).await,
            Self::OpenAi(c) => c.attempt(batch, glossary).await,
        }
    }

    pub fn model(&self) -> String {
        match self {
            Self::Gemini(c) => c.model(),
            Self::OpenAi(c) => c.model(),
        }
    }

    pub fn degradation_level(&self) -> u8 {
        match self {
            Self::Gemini(c) => c.degradation_level(),
            Self::OpenAi(c) => c.degradation_level(),
        }
    }

    pub fn set_degradation_level(&self, nivel: u8) {
        match self {
            Self::Gemini(c) => c.set_degradation_level(nivel),
            Self::OpenAi(c) => c.set_degradation_level(nivel),
        }
    }

    /// O que o provedor disse sobre a cota na última resposta, se disse alguma coisa.
    pub fn last_quota(&self) -> QuotaInfo {
        match self {
            Self::Gemini(c) => c.last_quota(),
            Self::OpenAi(c) => c.last_quota(),
        }
    }

    /// Troca para o próximo modelo do mesmo provedor que ainda não foi tentado.
    ///
    /// Devolve `None` quando não sobrou nenhum. A escolha usa o mesmo critério que ordena
    /// a lista mostrada na tela, então o substituto é sempre o melhor dos que restam.
    pub async fn switch_to_next_model(&self) -> Result<Option<String>> {
        match self {
            Self::Gemini(c) => c.switch_to_next_flash().await,
            Self::OpenAi(c) => c.switch_to_next_model().await,
        }
    }

    /// Modelos que a chave aceita, para a tela de configuração.
    pub async fn list_models(kind: ProviderKind, api_key: &str, base_url: &str) -> Result<Vec<ModelInfo>> {
        if kind.e_compativel_com_openai() {
            OpenAiClient::list_models(kind, api_key, base_url).await
        } else {
            GeminiClient::list_models(api_key).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_servico_tem_a_sua_raiz_de_api() {
        assert!(ProviderKind::Groq.base_url().contains("groq.com"));
        assert!(ProviderKind::OpenRouter.base_url().contains("openrouter.ai"));
        assert!(ProviderKind::OpenCodeZen.base_url().contains("opencode.ai/zen"));
        assert!(ProviderKind::Gemini.base_url().contains("googleapis.com"));
    }

    #[test]
    fn so_o_gemini_tem_dialeto_proprio() {
        assert!(!ProviderKind::Gemini.e_compativel_com_openai());
        assert!(ProviderKind::Groq.e_compativel_com_openai());
        assert!(ProviderKind::OpenRouter.e_compativel_com_openai());
        assert!(ProviderKind::OpenCodeZen.e_compativel_com_openai());
        assert!(ProviderKind::LmStudio.e_compativel_com_openai());
    }

    #[test]
    fn so_o_openrouter_conta_cota_por_conta() {
        assert!(ProviderKind::Groq.cota_por_modelo());
        assert!(ProviderKind::Gemini.cota_por_modelo());
        assert!(ProviderKind::OpenCodeZen.cota_por_modelo());
        // As 50/dia do OpenRouter valem para todos os modelos gratuitos somados.
        assert!(!ProviderKind::OpenRouter.cota_por_modelo());
    }

    #[test]
    fn perfil_sem_chave_ou_sem_modelo_nao_e_usavel() {
        let completo = ProviderProfile::novo(ProviderKind::Groq, "abc".into(), "llama".into());
        assert!(completo.usavel());

        let sem_chave = ProviderProfile::novo(ProviderKind::Groq, "  ".into(), "llama".into());
        assert!(!sem_chave.usavel());

        let sem_modelo = ProviderProfile::novo(ProviderKind::Groq, "abc".into(), "".into());
        assert!(!sem_modelo.usavel());

        let mut desligado = completo.clone();
        desligado.enabled = false;
        assert!(!desligado.usavel());

        // LM Studio não precisa de chave
        let lm = ProviderProfile::novo(ProviderKind::LmStudio, "".into(), "gemma-4-12b".into());
        assert!(lm.usavel());
        let lm_sem_modelo = ProviderProfile::novo(ProviderKind::LmStudio, "".into(), "".into());
        assert!(!lm_sem_modelo.usavel());
    }

    #[test]
    fn perfis_recebem_ids_distintos() {
        let a = ProviderProfile::novo(ProviderKind::Groq, "k".into(), "m".into());
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = ProviderProfile::novo(ProviderKind::Groq, "k".into(), "m".into());
        assert_ne!(a.id, b.id);
    }
}
