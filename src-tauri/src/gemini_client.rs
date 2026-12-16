// src-tauri/src/gemini_client.rs
// Cliente HTTP da API REST do Gemini (camada gratuita do Google AI Studio).
//
// Este módulo faz UMA tentativa por chamada e classifica a falha. Quem decide esperar,
// repetir, dividir o lote ou desistir é o `pipeline`, que é quem tem o handle do app
// para emitir eventos de progresso e a flag de cancelamento.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::batcher::Batch;
use crate::config::API_BASE;
use crate::error::{Result, SubLocError};
use crate::model_rank;
use crate::provider::{
    CallError, ClientSettings, GlossaryEntry, ModelInfo, ProviderKind, QuotaInfo, TranslationResult,
};

pub struct GeminiClient {
    http: reqwest::Client,
    api_key: String,
    /// Trocável em tempo de execução: se o modelo configurado tiver sido aposentado, o
    /// pipeline pergunta à API qual existe hoje e troca sem interromper a tradução.
    model: RwLock<String>,
    system_prompt: String,
    source_lang_hint: String,
    /// Quantos campos opcionais já foram retirados do payload (ver `NIVEIS_DE_DEGRADACAO`).
    ///
    /// Modelos de gerações diferentes aceitam conjuntos diferentes de campos, e quando um
    /// recusa não dá para saber qual foi pela mensagem — a API costuma responder só
    /// "Request contains an invalid argument". Então os campos saem um a um, do mais
    /// dispensável para o menos, até a requisição passar.
    degradacao: AtomicU8,
    /// Modelos já usados nesta execução. Evita voltar para um que acabou de recusar o
    /// trabalho quando estamos procurando alternativa.
    tentados: Mutex<Vec<String>>,
    /// Cota que a API revelou ao recusar uma requisicao. O Gemini nao manda saldo em
    /// cabecalho como o Groq: o numero so aparece no corpo do erro 429.
    ultima_cota: Mutex<QuotaInfo>,
}

impl GeminiClient {
    pub fn new(settings: ClientSettings) -> Result<Self> {
        if settings.api_key.trim().is_empty() {
            return Err(SubLocError::MissingApiKey);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(240))
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        Ok(Self {
            http,
            api_key: settings.api_key.trim().to_string(),
            model: RwLock::new(settings.model),
            system_prompt: settings.system_prompt,
            source_lang_hint: settings.source_lang_hint.trim().to_string(),
            degradacao: AtomicU8::new(settings.degradation),
            tentados: Mutex::new(settings.exhausted_models),
            ultima_cota: Mutex::new(QuotaInfo::default()),
        })
    }

    /// Modelos que a chave do usuário pode usar com `generateContent`.
    /// Existe porque o Google renomeia modelo com frequência: em vez de chutar um nome,
    /// a UI mostra a lista que a própria API devolve.
    pub async fn list_models(api_key: &str) -> Result<Vec<ModelInfo>> {
        let api_key = api_key.trim();
        if api_key.is_empty() {
            return Err(SubLocError::MissingApiKey);
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        let response = http
            .get(format!("{API_BASE}/models?pageSize=200"))
            .header("x-goog-api-key", api_key)
            .send()
            .await
            .map_err(|e| SubLocError::Network(e.to_string()))?;

        let status = response.status();
        let body = response.text().await.map_err(|e| SubLocError::Network(e.to_string()))?;
        if !status.is_success() {
            return Err(SubLocError::Api(extract_api_message(&body, status.as_u16())));
        }

        let parsed: Value = serde_json::from_str(&body)?;
        let mut models: Vec<ModelInfo> = parsed["models"]
            .as_array()
            .map(|arr| arr.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|m| {
                m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|ms| ms.iter().any(|v| v.as_str() == Some("generateContent")))
            })
            .filter_map(|m| {
                let name = m["name"].as_str().unwrap_or_default().trim_start_matches("models/");
                // Gerador de imagem, TTS e transcritor nem aparecem: nao traduzem nada.
                if name.is_empty() || !model_rank::traduz_texto(name) {
                    return None;
                }
                Some(ModelInfo {
                    name: name.to_string(),
                    display_name: m["displayName"].as_str().unwrap_or(name).to_string(),
                    recommended: model_rank::recomendado(ProviderKind::Gemini, name),
                })
            })
            .collect();

        // Ordenados pelo mesmo critério da escolha automática, então o primeiro da lista
        // é sempre o modelo que este app recomendaria.
        models.sort_by(|a, b| {
            model_rank::ordem(ProviderKind::Gemini, &a.name)
                .cmp(&model_rank::ordem(ProviderKind::Gemini, &b.name))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(models)
    }

    pub fn last_quota(&self) -> QuotaInfo {
        self.ultima_cota.lock().map(|q| *q).unwrap_or_default()
    }

    /// Quantos campos opcionais ja foram retirados do payload.
    pub fn degradation_level(&self) -> u8 {
        self.degradacao.load(Ordering::Relaxed)
    }

    /// Ajusta o nivel ao trocar de modelo — cada um tem as suas manias.
    pub fn set_degradation_level(&self, nivel: u8) {
        self.degradacao.store(nivel, Ordering::Relaxed);
    }

    /// Modelo em uso agora.
    pub fn model(&self) -> String {
        self.model.read().map(|m| m.clone()).unwrap_or_default()
    }

    /// Troca para o próximo modelo Flash que a chave aceita e que ainda não foi tentado.
    ///
    /// Serve para os dois jeitos de um modelo deixar de funcionar: o nome foi aposentado
    /// (404) ou está sobrecarregado (503). Devolve `None` quando não sobrou alternativa.
    pub async fn switch_to_next_flash(&self) -> Result<Option<String>> {
        let atual = self.model();
        if let Ok(mut tentados) = self.tentados.lock() {
            if !tentados.contains(&atual) {
                tentados.push(atual);
            }
        }
        let ja_tentados = self.tentados.lock().map(|t| t.clone()).unwrap_or_default();

        let disponiveis = Self::list_models(&self.api_key).await?;
        let escolhido = pick_flash(&disponiveis, &ja_tentados);

        if let Some(novo) = &escolhido {
            if let Ok(mut modelo) = self.model.write() {
                *modelo = novo.clone();
            }
            if let Ok(mut tentados) = self.tentados.lock() {
                tentados.push(novo.clone());
            }
        }
        Ok(escolhido)
    }

    /// Uma tentativa de traduzir um lote.
    pub async fn attempt(
        &self,
        batch: &Batch,
        glossary: &[GlossaryEntry],
    ) -> std::result::Result<TranslationResult, CallError> {
        let url = format!("{API_BASE}/models/{}:generateContent", self.model());
        let payload = self.build_payload(batch, glossary);

        let response = self
            .http
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() || e.is_connect() {
                    CallError::Transient(format!("rede indisponível: {e}"))
                } else {
                    CallError::Transient(e.to_string())
                }
            })?;

        let status = response.status().as_u16();
        let body = response
            .text()
            .await
            .map_err(|e| CallError::Transient(format!("resposta ilegível: {e}")))?;

        match status {
            200 => parse_success(&body, batch),
            429 => {
                // O corpo do 429 traz o valor da cota que estourou — e e a unica vez que o
                // Gemini revela esse numero.
                if let Some(limite) = extract_quota_value(&body) {
                    if let Ok(mut cota) = self.ultima_cota.lock() {
                        cota.limit = Some(limite);
                        cota.remaining = Some(0);
                    }
                }
                Err(classify_rate_limit(&body))
            }
            400 => {
                let message = extract_api_message(&body, status);
                let nivel = self.degradacao.load(Ordering::Relaxed);
                if nivel < NIVEIS_DE_DEGRADACAO.len() as u8 {
                    // Tira o próximo campo opcional e deixa o pipeline repetir o lote.
                    self.degradacao.store(nivel + 1, Ordering::Relaxed);
                    return Err(CallError::Transient(format!(
                        "\"{}\" recusou a requisição ({message}); repetindo sem {}",
                        self.model(),
                        NIVEIS_DE_DEGRADACAO[nivel as usize]
                    )));
                }
                Err(CallError::Fatal(message))
            }
            403 => Err(CallError::Fatal(extract_api_message(&body, status))),
            401 => Err(CallError::Fatal(
                "chave de API inválida ou sem permissão. Confira a chave nas configurações.".to_string(),
            )),
            404 => Err(CallError::ModelNotFound(self.model())),
            503 => Err(CallError::Overloaded),
            500..=599 => Err(CallError::Transient(format!(
                "erro {status} no servidor do Gemini"
            ))),
            other => Err(CallError::Transient(extract_api_message(&body, other))),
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

        let mut cabecalho = String::from(
            "Localize para português brasileiro as falas abaixo, seguindo todas as regras.",
        );
        if !self.source_lang_hint.is_empty() {
            cabecalho.push_str(&format!(
                "\nIdioma predominante da obra: {}. Ainda assim, traduza falas em qualquer outro idioma que apareça.",
                self.source_lang_hint
            ));
        }
        let user_text = format!(
            "{cabecalho}\n\n{}",
            serde_json::to_string(&json!({ "lines": linhas })).unwrap_or_default()
        );

        let nivel = self.degradacao.load(Ordering::Relaxed);

        // `responseMimeType` nunca sai: é ele que mantém a resposta parseável.
        let mut generation_config = json!({
            "temperature": 0.35,
            "topP": 0.95,
            "responseMimeType": "application/json",
        });
        // Legenda não precisa de raciocínio, e deixá-lo ligado é o que mais custa tempo.
        match nivel {
            0 => generation_config["thinkingConfig"] = json!({ "thinkingBudget": 0 }),
            1 => generation_config["thinkingConfig"] = json!({ "thinkingLevel": "low" }),
            _ => {}
        }
        if nivel < 4 {
            generation_config["responseSchema"] = response_schema();
        }

        let mut payload = json!({
            "systemInstruction": { "parts": [{ "text": instrucao }] },
            "contents": [{ "role": "user", "parts": [{ "text": user_text }] }],
            "generationConfig": generation_config,
        });

        if nivel < 3 {
            // Diálogo de filme tem palavrão, violência e sexo. Sem desligar os filtros, um
            // lote inteiro volta bloqueado e a legenda fica com buracos.
            payload["safetySettings"] = json!([
                { "category": "HARM_CATEGORY_HARASSMENT", "threshold": "BLOCK_NONE" },
                { "category": "HARM_CATEGORY_HATE_SPEECH", "threshold": "BLOCK_NONE" },
                { "category": "HARM_CATEGORY_SEXUALLY_EXPLICIT", "threshold": "BLOCK_NONE" },
                { "category": "HARM_CATEGORY_DANGEROUS_CONTENT", "threshold": "BLOCK_NONE" },
            ]);
        }

        payload
    }
}

/// O que muda no payload a cada recusa do modelo, na ordem em que é tentado.
///
/// Os dois primeiros passos são sobre desligar o "raciocínio" do modelo, que é o que mais
/// pesa no tempo de tradução: legenda não precisa dele, e ligado ele chega a quadruplicar
/// a duração de cada lote. Cada geração de modelo aceita um jeito diferente de desligar
/// (`thinkingBudget` numa, `thinkingLevel` noutra) e a API não diz qual — por isso a
/// tentativa em sequência, em vez de abrir mão do controle de uma vez.
///
/// Só depois disso é que campos realmente úteis começam a cair:
/// `safetySettings` (sem ele, lote com palavrão pode voltar bloqueado — o pipeline já
/// trata como falha transitória) e `responseSchema` (o formato passa a depender só do
/// prompt e do `responseMimeType`).
const NIVEIS_DE_DEGRADACAO: [&str; 4] = [
    "o orçamento de raciocínio (tentando pelo nível)",
    "o controle de raciocínio",
    "os ajustes de segurança",
    "o esquema de resposta",
];

/// Escolhe o melhor Flash de uma lista devolvida pela API, ignorando os já descartados.
///
/// Usa exatamente o mesmo critério que ordena a lista mostrada na tela, para a escolha
/// automática nunca divergir do que o app recomenda ao usuário.
fn pick_flash(models: &[ModelInfo], excluir: &[String]) -> Option<String> {
    models
        .iter()
        .filter(|m| m.name.contains("flash"))
        .filter(|m| model_rank::traduz_texto(&m.name))
        .filter(|m| !excluir.contains(&m.name))
        .min_by_key(|m| model_rank::ordem(ProviderKind::Gemini, &m.name))
        .map(|m| m.name.clone())
}

fn response_schema() -> Value {
    json!({
        "type": "OBJECT",
        "properties": {
            "translations": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "id": { "type": "INTEGER" },
                        "text": { "type": "STRING" },
                    },
                    "required": ["id", "text"],
                    "propertyOrdering": ["id", "text"],
                },
            },
            "glossary": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "source": { "type": "STRING" },
                        "target": { "type": "STRING" },
                    },
                    "required": ["source", "target"],
                    "propertyOrdering": ["source", "target"],
                },
            },
        },
        "required": ["translations"],
        "propertyOrdering": ["translations", "glossary"],
    })
}

/// O `id` volta como número quase sempre, mas alguns modelos entregam como string.
#[derive(Deserialize)]
#[serde(untagged)]
enum LocalId {
    Num(i64),
    Text(String),
}

impl LocalId {
    fn value(&self) -> Option<usize> {
        match self {
            Self::Num(n) => usize::try_from(*n).ok(),
            Self::Text(s) => s.trim().parse().ok(),
        }
    }
}

#[derive(Deserialize)]
struct TranslationItem {
    id: LocalId,
    text: String,
}

#[derive(Deserialize)]
struct GlossaryItem {
    source: String,
    target: String,
}

#[derive(Deserialize)]
struct ModelAnswer {
    translations: Vec<TranslationItem>,
    #[serde(default)]
    glossary: Vec<GlossaryItem>,
}

fn parse_success(body: &str, batch: &Batch) -> std::result::Result<TranslationResult, CallError> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| CallError::Transient(format!("resposta da API não é JSON: {e}")))?;

    if let Some(reason) = parsed["promptFeedback"]["blockReason"].as_str() {
        return Err(CallError::Transient(format!("lote bloqueado pela API ({reason})")));
    }

    let candidate = parsed["candidates"]
        .get(0)
        .ok_or_else(|| CallError::Transient("a API não devolveu nenhuma resposta".to_string()))?;

    let finish = candidate["finishReason"].as_str().unwrap_or("STOP");
    if finish == "MAX_TOKENS" {
        return Err(CallError::Transient("resposta truncada (lote grande demais)".to_string()));
    }

    // Modelos com "pensamento" devolvem partes marcadas como `thought` que não fazem
    // parte da resposta em si.
    let text: String = candidate["content"]["parts"]
        .as_array()
        .map(|parts| parts.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|p| p["thought"].as_bool() != Some(true))
        .filter_map(|p| p["text"].as_str())
        .collect();

    if text.trim().is_empty() {
        return Err(CallError::Transient(format!(
            "a API devolveu uma resposta vazia (finishReason: {finish})"
        )));
    }

    parse_model_answer(&text, batch)
}

/// Le o JSON de traducao que o modelo devolveu.
///
/// Vale para qualquer provedor: o formato pedido e o mesmo, e os cuidados tambem — crases
/// em volta do JSON, `id` que veio como string, e linha inventada que nao estava no lote.
pub fn parse_model_answer(
    text: &str,
    batch: &Batch,
) -> std::result::Result<TranslationResult, CallError> {
    let answer: ModelAnswer = serde_json::from_str(strip_code_fence(text))
        .map_err(|e| CallError::Transient(format!("JSON da tradução malformado: {e}")))?;

    let validos: std::collections::HashSet<usize> =
        batch.items.iter().map(|i| i.local_id).collect();

    let mut result = TranslationResult::default();
    for item in answer.translations {
        let Some(id) = item.id.value() else { continue };
        // Ignora id que não estava no lote: o modelo alucinou uma linha a mais e inserir
        // isso corromperia o alinhamento com o arquivo.
        if validos.contains(&id) {
            result.translations.insert(id, item.text);
        }
    }
    result.glossary = answer
        .glossary
        .into_iter()
        .filter(|g| !g.source.trim().is_empty() && !g.target.trim().is_empty())
        .map(|g| GlossaryEntry { source: g.source, target: g.target })
        .collect();

    if result.translations.is_empty() {
        return Err(CallError::Transient(
            "a resposta não trouxe nenhuma fala traduzida".to_string(),
        ));
    }

    Ok(result)
}

/// Tira as crases de bloco de código que alguns modelos insistem em colocar em volta do
/// JSON mesmo com `responseMimeType: application/json`.
fn strip_code_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(sem_abertura) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let sem_abertura = sem_abertura.strip_prefix("json").unwrap_or(sem_abertura);
    sem_abertura.trim().strip_suffix("```").unwrap_or(sem_abertura).trim()
}

/// Separa "estourei a cota do minuto" de "estourei a cota do dia".
fn classify_rate_limit(body: &str) -> CallError {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let detalhes = parsed["error"]["details"].as_array().cloned().unwrap_or_default();

    let diario = detalhes.iter().any(|d| {
        d["violations"]
            .as_array()
            .is_some_and(|vs| {
                vs.iter().any(|v| {
                    let quota = v["quotaId"].as_str().unwrap_or("").to_lowercase();
                    let metric = v["quotaMetric"].as_str().unwrap_or("").to_lowercase();
                    quota.contains("perday") || metric.contains("per_day") || metric.contains("perday")
                })
            })
    }) || parsed["error"]["message"]
        .as_str()
        .unwrap_or("")
        .to_lowercase()
        .contains("per day");

    if diario {
        return CallError::DailyLimit;
    }

    let retry_after = detalhes
        .iter()
        .find_map(|d| d["retryDelay"].as_str())
        .and_then(parse_duration_secs);

    // Uma espera enorme não é limite de minuto — é a cota do dia por outro nome.
    if retry_after.is_some_and(|d| d > Duration::from_secs(600)) {
        return CallError::DailyLimit;
    }

    CallError::RateLimited {
        retry_after,
        detail: Some(extract_api_message(body, 429).chars().take(220).collect()),
    }
}

/// Converte o `retryDelay` do Google (`"38s"`, `"1.5s"`) em `Duration`.
fn parse_duration_secs(raw: &str) -> Option<Duration> {
    let segundos: f64 = raw.trim().trim_end_matches('s').parse().ok()?;
    if segundos.is_finite() && segundos >= 0.0 {
        Some(Duration::from_secs_f64(segundos.min(3600.0)))
    } else {
        None
    }
}

/// Mensagem legível a partir do corpo de erro da API.
/// Valor da cota que estourou, quando a API informa (`quotaValue` no QuotaFailure).
fn extract_quota_value(body: &str) -> Option<u32> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    parsed["error"]["details"].as_array()?.iter().find_map(|d| {
        d["violations"].as_array()?.iter().find_map(|v| {
            v["quotaValue"]
                .as_str()
                .and_then(|s| s.parse::<u32>().ok())
                .or_else(|| v["quotaValue"].as_u64().map(|n| n as u32))
        })
    })
}

fn extract_api_message(body: &str, status: u16) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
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
        json!({
            "candidates": [{ "content": { "parts": [{ "text": texto }] }, "finishReason": "STOP" }]
        })
        .to_string()
    }

    fn cliente_no_nivel(nivel: u8) -> GeminiClient {
        GeminiClient::new(ClientSettings {
            api_key: "chave-de-teste".into(),
            model: "gemini-flash".into(),
            system_prompt: "prompt".into(),
            source_lang_hint: String::new(),
            degradation: nivel,
            exhausted_models: Vec::new(),
            base_url: crate::provider::ProviderKind::Gemini.base_url().to_string(),
        })
        .expect("cliente")
    }

    #[test]
    fn cada_nivel_de_degradacao_tira_exatamente_um_campo() {
        let completo = cliente_no_nivel(0).build_payload(&lote(), &[]);
        assert!(completo["generationConfig"]["thinkingConfig"].is_object());
        assert!(completo["safetySettings"].is_array());
        assert!(completo["generationConfig"]["responseSchema"].is_object());

        // Antes de abrir mão do controle de raciocínio, tenta o outro nome do campo.
        let outro_nome = cliente_no_nivel(1).build_payload(&lote(), &[]);
        assert_eq!(outro_nome["generationConfig"]["thinkingConfig"]["thinkingLevel"], "low");
        assert!(outro_nome["safetySettings"].is_array());

        let sem_raciocinio = cliente_no_nivel(2).build_payload(&lote(), &[]);
        assert!(sem_raciocinio["generationConfig"]["thinkingConfig"].is_null());
        assert!(sem_raciocinio["safetySettings"].is_array());

        let sem_seguranca = cliente_no_nivel(3).build_payload(&lote(), &[]);
        assert!(sem_seguranca["safetySettings"].is_null());
        assert!(sem_seguranca["generationConfig"]["responseSchema"].is_object());

        let minimo = cliente_no_nivel(4).build_payload(&lote(), &[]);
        assert!(minimo["generationConfig"]["responseSchema"].is_null());
        // O que nunca pode sair: sem isto a resposta deixa de ser JSON.
        assert_eq!(minimo["generationConfig"]["responseMimeType"], "application/json");
        assert!(minimo["contents"][0]["parts"][0]["text"].is_string());
    }

    #[test]
    fn le_traducoes_da_resposta() {
        let body = resposta(r#"{"translations":[{"id":1,"text":"Olá"},{"id":2,"text":"Mundo"}]}"#);
        let r = parse_success(&body, &lote()).expect("resposta válida");
        assert_eq!(r.translations.get(&1).map(String::as_str), Some("Olá"));
        assert_eq!(r.translations.get(&2).map(String::as_str), Some("Mundo"));
    }

    #[test]
    fn aceita_id_em_string_e_crases() {
        let body = resposta("```json\n{\"translations\":[{\"id\":\"1\",\"text\":\"Olá\"}]}\n```");
        let r = parse_success(&body, &lote()).expect("resposta válida");
        assert_eq!(r.translations.len(), 1);
    }

    #[test]
    fn descarta_id_que_nao_estava_no_lote() {
        let body = resposta(r#"{"translations":[{"id":1,"text":"Olá"},{"id":99,"text":"?"}]}"#);
        let r = parse_success(&body, &lote()).expect("resposta válida");
        assert_eq!(r.translations.len(), 1);
        assert!(!r.translations.contains_key(&99));
    }

    #[test]
    fn resposta_truncada_e_transitoria() {
        let body = json!({
            "candidates": [{ "content": { "parts": [{ "text": "{" }] }, "finishReason": "MAX_TOKENS" }]
        })
        .to_string();
        assert!(matches!(parse_success(&body, &lote()), Err(CallError::Transient(_))));
    }

    fn modelos(nomes: &[&str]) -> Vec<ModelInfo> {
        nomes
            .iter()
            .map(|n| ModelInfo {
                name: n.to_string(),
                display_name: n.to_string(),
                recommended: model_rank::recomendado(ProviderKind::Gemini, n),
            })
            .collect()
    }

    #[test]
    fn escolhe_o_flash_estavel_mais_novo() {
        let disponiveis = modelos(&[
            "gemini-2.0-flash",
            "gemini-2.5-flash",
            "gemini-3-flash",
            "gemini-3-pro",
        ]);
        assert_eq!(pick_flash(&disponiveis, &[]), Some("gemini-3-flash".to_string()));
    }

    #[test]
    fn prefere_apelido_curto_ao_instantaneo_datado() {
        let disponiveis = modelos(&["gemini-3-flash-001", "gemini-3-flash"]);
        assert_eq!(pick_flash(&disponiveis, &[]), Some("gemini-3-flash".to_string()));
    }

    #[test]
    fn so_usa_lite_ou_preview_se_nao_houver_outro() {
        let completo = modelos(&["gemini-3-flash-lite", "gemini-3-flash"]);
        assert_eq!(pick_flash(&completo, &[]), Some("gemini-3-flash".to_string()));

        let estavel = modelos(&["gemini-3-flash-preview", "gemini-2.5-flash"]);
        assert_eq!(pick_flash(&estavel, &[]), Some("gemini-2.5-flash".to_string()));

        let so_lite = modelos(&["gemini-3-flash-lite"]);
        assert_eq!(pick_flash(&so_lite, &[]), Some("gemini-3-flash-lite".to_string()));
    }

    #[test]
    fn ignora_flash_que_nao_traduz_texto() {
        let disponiveis = modelos(&[
            "gemini-embedding-flash",
            "gemini-2.5-flash-tts",
            "gemini-2.5-flash-image",
            "gemini-2.5-flash-live",
            "gemini-2.5-flash",
        ]);
        assert_eq!(pick_flash(&disponiveis, &[]), Some("gemini-2.5-flash".to_string()));
    }

    #[test]
    fn pula_os_modelos_ja_descartados() {
        let disponiveis = modelos(&["gemini-3.8-flash", "gemini-3-flash", "gemini-2.5-flash"]);
        let descartados = vec!["gemini-3.8-flash".to_string(), "gemini-3-flash".to_string()];
        assert_eq!(
            pick_flash(&disponiveis, &descartados),
            Some("gemini-2.5-flash".to_string())
        );
        // Todos descartados: não sobra alternativa para oferecer.
        let todos: Vec<String> = disponiveis.iter().map(|m| m.name.clone()).collect();
        assert_eq!(pick_flash(&disponiveis, &todos), None);
    }

    #[test]
    fn sem_flash_nenhum_nao_chuta() {
        assert_eq!(pick_flash(&modelos(&["gemini-3-pro", "text-bison"]), &[]), None);
    }

    #[test]
    fn reconhece_limite_diario() {
        let body = json!({
            "error": {
                "code": 429,
                "message": "Quota exceeded",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                    "violations": [{ "quotaId": "GenerateRequestsPerDayPerProjectPerModel-FreeTier" }]
                }]
            }
        })
        .to_string();
        assert!(matches!(classify_rate_limit(&body), CallError::DailyLimit));
    }

    #[test]
    fn reconhece_limite_por_minuto_com_retry_delay() {
        let body = json!({
            "error": {
                "code": 429,
                "message": "Quota exceeded",
                "details": [
                    { "@type": "type.googleapis.com/google.rpc.QuotaFailure",
                      "violations": [{ "quotaId": "GenerateRequestsPerMinutePerProjectPerModel-FreeTier" }] },
                    { "@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "21s" }
                ]
            }
        })
        .to_string();
        match classify_rate_limit(&body) {
            CallError::RateLimited { retry_after, .. } => {
                assert_eq!(retry_after, Some(Duration::from_secs(21)));
            }
            other => panic!("esperava RateLimited, veio {other:?}"),
        }
    }
}
