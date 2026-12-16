// src-tauri/src/checkpoint.rs
// Progresso parcial em disco.
//
// A camada gratuita do Gemini tem limite diário. Traduzir um filme longo pode esbarrar
// nele, o app pode ser fechado no meio, a internet pode cair. Nada disso pode custar ao
// usuário a cota já gasta: a cada lote concluído o progresso vai para o disco, e a
// próxima abertura do mesmo arquivo retoma de onde parou.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::data_dir;
use crate::util::agora_iso;
use crate::error::Result;
use crate::provider::GlossaryEntry;
use crate::parser::SubtitleFile;

const CHECKPOINT_VERSION: u32 = 1;
const CHECKPOINT_DIR: &str = "checkpoints";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub version: u32,
    pub source_path: String,
    /// Hash do conteúdo do arquivo de origem. É o que garante que o progresso salvo
    /// pertence mesmo a este arquivo — se a legenda foi trocada ou editada, o checkpoint
    /// é descartado em vez de produzir uma saída desalinhada.
    pub source_hash: String,
    pub model: String,
    pub total_events: usize,
    /// `id` do evento → texto final traduzido (tags já restauradas).
    pub translations: BTreeMap<usize, String>,
    /// Termos fixados pelos lotes já traduzidos, para manter a consistência na retomada.
    #[serde(default)]
    pub glossary: Vec<(String, String)>,
    pub updated_at: String,
}

impl Checkpoint {
    pub fn new(subtitle: &SubtitleFile, model: &str) -> Self {
        Self {
            version: CHECKPOINT_VERSION,
            source_path: subtitle.path.to_string_lossy().to_string(),
            source_hash: subtitle.content_hash(),
            model: model.to_string(),
            total_events: subtitle.events.len(),
            translations: BTreeMap::new(),
            glossary: Vec::new(),
            updated_at: String::new(),
        }
    }

    pub fn glossary_entries(&self) -> Vec<GlossaryEntry> {
        self.glossary
            .iter()
            .map(|(source, target)| GlossaryEntry { source: source.clone(), target: target.clone() })
            .collect()
    }

    /// Acrescenta termos novos ao glossário, sem repetir e sem deixá-lo crescer para
    /// sempre — ele viaja em todo prompt, então cada entrada custa tokens em cada lote.
    pub fn merge_glossary(&mut self, novos: &[GlossaryEntry], limite: usize) {
        for entry in novos {
            let source = entry.source.trim();
            let target = entry.target.trim();
            if source.is_empty() || target.is_empty() {
                continue;
            }
            if self.glossary.iter().any(|(s, _)| s.eq_ignore_ascii_case(source)) {
                continue;
            }
            self.glossary.push((source.to_string(), target.to_string()));
        }
        if self.glossary.len() > limite {
            let excedente = self.glossary.len() - limite;
            self.glossary.drain(..excedente);
        }
    }
}

/// Caminho do checkpoint deste arquivo: nome legível + hash do caminho, para dois
/// arquivos de mesmo nome em pastas diferentes não se atropelarem.
pub fn checkpoint_path(app: &tauri::AppHandle, subtitle: &SubtitleFile) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};

    let dir = data_dir(app)?.join(CHECKPOINT_DIR);
    std::fs::create_dir_all(&dir)?;

    let stem = subtitle
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("legenda");
    let sanitizado: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(60)
        .collect();

    let digest = format!("{:x}", Sha256::digest(subtitle.path.to_string_lossy().as_bytes()));
    Ok(dir.join(format!("{sanitizado}-{}.subloc-progress.json", &digest[..8])))
}

/// Carrega o checkpoint deste arquivo, se existir e ainda corresponder a ele.
pub fn load(app: &tauri::AppHandle, subtitle: &SubtitleFile) -> Option<Checkpoint> {
    let path = checkpoint_path(app, subtitle).ok()?;
    let raw = std::fs::read_to_string(&path).ok()?;
    let checkpoint: Checkpoint = serde_json::from_str(&raw).ok()?;

    let compativel = checkpoint.version == CHECKPOINT_VERSION
        && checkpoint.source_hash == subtitle.content_hash()
        && checkpoint.total_events == subtitle.events.len();

    if compativel {
        Some(checkpoint)
    } else {
        // Progresso de outra versão do arquivo: inútil e perigoso. Fora.
        let _ = std::fs::remove_file(&path);
        None
    }
}

pub fn save(app: &tauri::AppHandle, subtitle: &SubtitleFile, checkpoint: &mut Checkpoint) -> Result<()> {
    checkpoint.updated_at = agora_iso();
    let path = checkpoint_path(app, subtitle)?;
    std::fs::write(&path, serde_json::to_vec_pretty(checkpoint)?)?;
    Ok(())
}

pub fn clear(app: &tauri::AppHandle, subtitle: &SubtitleFile) -> Result<()> {
    let path = checkpoint_path(app, subtitle)?;
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}
