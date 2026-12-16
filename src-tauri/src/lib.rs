// src-tauri/src/lib.rs
// Ponto de entrada da biblioteca Tauri: registra plugins, estado e comandos.

pub mod archive;
pub mod batcher;
pub mod checkpoint;
pub mod commands;
pub mod config;
pub mod error;
pub mod gemini_client;
pub mod model_rank;
pub mod openai_client;
pub mod parser;
pub mod pipeline;
pub mod provider;
pub mod providers;
pub mod usage;
pub mod tag_protector;
pub mod util;
pub mod writer;

use std::path::PathBuf;

use commands::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            if let Ok(dir) = config::data_dir(app.handle()) {
                registrar_panicos(dir);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::load_config,
            commands::save_config,
            commands::config_dir,
            commands::list_provider_models,
            commands::list_provider_kinds,
            commands::load_providers,
            commands::save_providers,
            commands::reset_provider_usage,
            commands::open_subtitle,
            commands::open_archive_entry,
            commands::discard_checkpoint,
            commands::translate_subtitle,
            commands::cancel_translation,
            commands::reveal_file,
        ])
        .run(tauri::generate_context!())
        .expect("erro ao iniciar o SubLocalizer");
}

/// Grava todo pânico em `<pasta de dados>/crash.log` antes de deixá-lo seguir.
///
/// Num app de janela sem console, um pânico some sem deixar rastro: a janela fecha e o
/// usuário fica sem nada para relatar. O arquivo é o que transforma "fechou sozinho" em
/// um diagnóstico.
fn registrar_panicos(dir: PathBuf) {
    let anterior = std::panic::take_hook();

    std::panic::set_hook(Box::new(move |info| {
        let mensagem = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "pânico sem mensagem".to_string());

        let local = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "local desconhecido".to_string());

        let linha = format!("[{}] {mensagem}\n  em {local}\n", util::agora_iso());

        if let Ok(mut arquivo) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("crash.log"))
        {
            use std::io::Write;
            let _ = arquivo.write_all(linha.as_bytes());
        }

        anterior(info);
    }));
}
