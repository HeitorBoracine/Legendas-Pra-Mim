// src-tauri/src/providers.rs
// A lista de provedores que o usuário montou, em ordem de preferência.
//
// Fica em `providers.json`, separado do `config.json`, porque a tela de configurações
// reescreve o `config.json` inteiro ao salvar — e porque esta lista carrega chaves de API
// de mais de um serviço, que é coisa para ficar num lugar só e bem delimitado.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{data_dir, AppConfig};
use crate::error::Result;
use crate::provider::{ProviderKind, ProviderProfile};

pub const PROVIDERS_FILE: &str = "providers.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProviderList {
    /// Ordem importa: é a ordem em que os provedores são tentados.
    pub profiles: Vec<ProviderProfile>,
}

impl ProviderList {
    /// Perfis que podem ser usados agora, na ordem de preferência.
    pub fn usaveis(&self) -> Vec<ProviderProfile> {
        self.profiles.iter().filter(|p| p.usavel()).cloned().collect()
    }
}

fn caminho(app: &tauri::AppHandle) -> Result<PathBuf> {
    Ok(data_dir(app)?.join(PROVIDERS_FILE))
}

/// Carrega a lista, criando-a a partir da configuração antiga na primeira vez.
pub fn load(app: &tauri::AppHandle, config: &AppConfig) -> ProviderList {
    if let Ok(caminho) = caminho(app) {
        if let Ok(raw) = std::fs::read_to_string(&caminho) {
            if let Ok(lista) = serde_json::from_str::<ProviderList>(&raw) {
                return lista;
            }
        }
    }

    // Primeira execução depois da atualização: o usuário já tinha uma chave do Gemini
    // configurada e não pode perdê-la só porque o app passou a aceitar vários provedores.
    let mut lista = ProviderList::default();
    if !config.api_key.trim().is_empty() {
        lista.profiles.push(ProviderProfile::novo(
            ProviderKind::Gemini,
            config.api_key.clone(),
            config.model.clone(),
        ));
        let _ = save(app, &lista);
    }
    lista
}

pub fn save(app: &tauri::AppHandle, lista: &ProviderList) -> Result<()> {
    std::fs::write(caminho(app)?, serde_json::to_vec_pretty(lista)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usaveis_respeita_a_ordem_e_descarta_o_que_nao_serve() {
        let mut lista = ProviderList::default();
        let mut desligado = ProviderProfile::novo(ProviderKind::Gemini, "a".into(), "m1".into());
        desligado.enabled = false;

        lista.profiles = vec![
            ProviderProfile::novo(ProviderKind::Groq, "chave".into(), "llama".into()),
            desligado,
            ProviderProfile::novo(ProviderKind::OpenRouter, "".into(), "m2".into()),
            ProviderProfile::novo(ProviderKind::OpenRouter, "chave".into(), "m3:free".into()),
        ];

        let usaveis = lista.usaveis();
        assert_eq!(usaveis.len(), 2);
        assert_eq!(usaveis[0].kind, ProviderKind::Groq);
        assert_eq!(usaveis[1].model, "m3:free");
    }
}
