// src-tauri/src/usage.rs
// Quanto de cota já foi gasto hoje, provedor a provedor.
//
// Existe por dois motivos. O primeiro é o usuário conseguir olhar a tela e saber quanto
// ainda dá para traduzir hoje, em vez de descobrir no meio de um episódio. O segundo é o
// app não perder tempo tentando de novo um provedor que ele já sabe estar esgotado —
// inclusive depois de fechar e reabrir.
//
// A contagem local vale para todo provedor. Quando o provedor informa o saldo real (o
// Groq manda em cabeçalho a cada resposta), esse número tem prioridade, porque conta
// também o que foi gasto fora deste app.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::provider::QuotaInfo;
use crate::util;

pub const USAGE_FILE: &str = "usage.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileUsage {
    /// Requisições que ESTE app fez hoje com este perfil.
    pub requests: u32,
    /// Teto diário, quando o provedor informa.
    pub limit: Option<u32>,
    /// Saldo informado pelo provedor na última resposta.
    pub remaining: Option<u32>,
    /// O perfil inteiro acabou hoje: não sobrou modelo nenhum com cota.
    pub exhausted: bool,
    /// Modelos DESTE perfil que já esgotaram hoje.
    ///
    /// Groq e Gemini contam a cota diária por modelo, não por conta: esgotar um não
    /// significa que o provedor acabou. Guardar quais já foram evita voltar a um modelo
    /// sem cota — inclusive depois de fechar o app.
    pub exhausted_models: Vec<String>,
}

impl ProfileUsage {
    /// Quantas requisições ainda dão para fazer hoje, quando dá para saber.
    pub fn restantes(&self) -> Option<u32> {
        if self.exhausted {
            return Some(0);
        }
        self.remaining
            .or_else(|| self.limit.map(|l| l.saturating_sub(self.requests)))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DailyUsage {
    /// Dia a que este registro se refere, no fuso do usuário.
    pub date: String,
    pub profiles: BTreeMap<String, ProfileUsage>,
}

impl DailyUsage {
    /// Zera o registro quando o dia virou.
    fn do_dia_de_hoje(mut self) -> Self {
        let hoje = util::hoje_local();
        if self.date != hoje {
            self = Self { date: hoje, profiles: BTreeMap::new() };
        }
        self
    }

    pub fn do_perfil(&self, profile_id: &str) -> ProfileUsage {
        self.profiles.get(profile_id).cloned().unwrap_or_default()
    }
}

fn caminho(app: &tauri::AppHandle) -> Option<PathBuf> {
    data_dir(app).ok().map(|dir| dir.join(USAGE_FILE))
}

pub fn load(app: &tauri::AppHandle) -> DailyUsage {
    caminho(app)
        .and_then(|c| std::fs::read_to_string(c).ok())
        .and_then(|raw| serde_json::from_str::<DailyUsage>(&raw).ok())
        .unwrap_or_default()
        .do_dia_de_hoje()
}

fn save(app: &tauri::AppHandle, registro: &DailyUsage) {
    if let Some(c) = caminho(app) {
        if let Ok(json) = serde_json::to_vec_pretty(registro) {
            let _ = std::fs::write(c, json);
        }
    }
}

/// Aplica uma alteração ao registro de hoje e grava.
fn alterar(app: &tauri::AppHandle, profile_id: &str, f: impl FnOnce(&mut ProfileUsage)) {
    let mut registro = load(app);
    f(registro.profiles.entry(profile_id.to_string()).or_default());
    save(app, &registro);
}

/// Conta mais uma requisição feita com este perfil.
pub fn record_request(app: &tauri::AppHandle, profile_id: &str) {
    alterar(app, profile_id, |uso| uso.requests += 1);
}

/// Guarda o saldo que o provedor informou.
pub fn record_quota(app: &tauri::AppHandle, profile_id: &str, cota: QuotaInfo) {
    if cota.is_empty() {
        return;
    }
    alterar(app, profile_id, |uso| {
        if cota.limit.is_some() {
            uso.limit = cota.limit;
        }
        if cota.remaining.is_some() {
            uso.remaining = cota.remaining;
            // O provedor dizendo "zero" é mais confiável que a nossa contagem.
            if cota.remaining == Some(0) {
                uso.exhausted = true;
            }
        }
    });
}

/// Marca que um modelo específico deste perfil bateu no teto diário.
pub fn mark_model_exhausted(app: &tauri::AppHandle, profile_id: &str, model: &str) {
    alterar(app, profile_id, |uso| {
        if !uso.exhausted_models.iter().any(|m| m == model) {
            uso.exhausted_models.push(model.to_string());
        }
    });
}

/// Modelos deste perfil que já esgotaram hoje.
pub fn exhausted_models(app: &tauri::AppHandle, profile_id: &str) -> Vec<String> {
    load(app).do_perfil(profile_id).exhausted_models
}

/// Marca que este perfil bateu no teto diário.
pub fn mark_exhausted(app: &tauri::AppHandle, profile_id: &str) {
    alterar(app, profile_id, |uso| {
        uso.exhausted = true;
        uso.remaining = Some(0);
    });
}

/// Esquece que este perfil estava esgotado (o usuário pediu para tentar de novo).
pub fn clear(app: &tauri::AppHandle, profile_id: &str) {
    alterar(app, profile_id, |uso| {
        uso.exhausted = false;
        uso.remaining = None;
        uso.exhausted_models.clear();
    });
}

/// Este perfil já se esgotou hoje?
///
/// A virada de dia usada aqui é a do relógio do usuário, e a do provedor pode ser outra
/// (o Google reseta à meia-noite do Pacífico). O erro possível é só para o lado seguro:
/// no máximo uma requisição perdida por perfil, que volta a marcar o perfil como
/// esgotado.
pub fn is_exhausted(app: &tauri::AppHandle, profile_id: &str) -> bool {
    load(app).do_perfil(profile_id).exhausted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registro_de_outro_dia_e_descartado() {
        let antigo = DailyUsage {
            date: "2000-01-01".to_string(),
            profiles: BTreeMap::from([("x".to_string(), ProfileUsage { requests: 99, ..Default::default() })]),
        };
        let hoje = antigo.do_dia_de_hoje();
        assert_eq!(hoje.date, util::hoje_local());
        assert!(hoje.profiles.is_empty());
    }

    #[test]
    fn registro_do_mesmo_dia_e_preservado() {
        let atual = DailyUsage {
            date: util::hoje_local(),
            profiles: BTreeMap::from([("x".to_string(), ProfileUsage { requests: 7, ..Default::default() })]),
        };
        assert_eq!(atual.do_dia_de_hoje().do_perfil("x").requests, 7);
    }

    #[test]
    fn esgotar_um_modelo_nao_esgota_o_perfil() {
        // No Groq a cota é por modelo: acabar um não quer dizer que o provedor acabou.
        let uso = ProfileUsage {
            exhausted_models: vec!["llama-x".into()],
            ..Default::default()
        };
        assert!(!uso.exhausted);
        assert_eq!(uso.exhausted_models.len(), 1);
    }

    #[test]
    fn saldo_do_provedor_tem_prioridade_sobre_a_conta_local() {
        // A conta local diria 100 - 10 = 90, mas o provedor sabe o que foi gasto fora daqui.
        let uso = ProfileUsage { requests: 10, limit: Some(100), remaining: Some(42), ..Default::default() };
        assert_eq!(uso.restantes(), Some(42));
    }

    #[test]
    fn sem_saldo_informado_cai_para_a_conta_local() {
        let uso = ProfileUsage { requests: 10, limit: Some(100), remaining: None, ..Default::default() };
        assert_eq!(uso.restantes(), Some(90));
    }

    #[test]
    fn sem_teto_conhecido_nao_inventa_numero() {
        let uso = ProfileUsage { requests: 10, limit: None, remaining: None, ..Default::default() };
        assert_eq!(uso.restantes(), None);
    }

    #[test]
    fn esgotado_zera_o_saldo_mesmo_com_teto_alto() {
        let uso = ProfileUsage { requests: 3, limit: Some(1000), exhausted: true, ..Default::default() };
        assert_eq!(uso.restantes(), Some(0));
    }
}
