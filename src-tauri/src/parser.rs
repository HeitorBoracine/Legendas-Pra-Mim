// src-tauri/src/parser.rs
// Leitura e modelagem do arquivo de legenda.
//
// Estratégia central: o arquivo original é guardado INTEIRO, linha a linha, do jeito que
// veio. Cada "evento" (fala) guarda apenas em quais linhas o seu texto mora. Na hora de
// escrever o arquivo traduzido, tudo é copiado tal e qual e só as linhas de texto são
// trocadas. Assim nenhum cabeçalho, estilo, numeração, timestamp, comentário ou seção
// desconhecida pode se perder — nem mesmo coisas que este parser não entende.

use std::path::{Path, PathBuf};

use crate::error::{Result, SubLocError};

/// Extensões de legenda que o app abre. Usada também para achar legendas dentro de um
/// arquivo compactado.
pub const EXTENSOES_LEGENDA: [&str; 4] = ["srt", "ass", "ssa", "vtt"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtitleFormat {
    Srt,
    Ass,
    Vtt,
}

impl SubtitleFormat {
    pub fn from_extension(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "srt" => Ok(Self::Srt),
            "ass" | "ssa" => Ok(Self::Ass),
            "vtt" => Ok(Self::Vtt),
            other => Err(SubLocError::UnsupportedFormat(if other.is_empty() {
                "(sem extensão)".to_string()
            } else {
                format!(".{other}")
            })),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Srt => "SRT",
            Self::Ass => "ASS/SSA",
            Self::Vtt => "WebVTT",
        }
    }
}

/// Uma fala do arquivo — o único pedaço que a IA chega a ver.
#[derive(Debug, Clone)]
pub struct Event {
    /// Índice sequencial no arquivo (0-based). É a chave usada no checkpoint.
    pub id: usize,
    /// Primeira linha (em `SubtitleFile::lines`) ocupada pelo texto.
    pub line_start: usize,
    /// Última linha ocupada pelo texto (inclusiva).
    pub line_end: usize,
    /// No ASS, tudo que vem antes do campo `Text` na linha `Dialogue:` (camada, tempos,
    /// estilo, ator, margens, efeito). Vazio nos outros formatos.
    pub prefix: String,
    /// Texto bruto da fala, com as tags inline ainda dentro. Linhas unidas por `\n`.
    pub text: String,
    /// Início/fim apenas para exibir na UI — nunca são reescritos, as linhas originais são.
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone)]
pub struct SubtitleFile {
    pub format: SubtitleFormat,
    pub path: PathBuf,
    /// Arquivo original, linha a linha, sem o terminador de linha.
    pub lines: Vec<String>,
    /// Terminador de linha dominante no original.
    pub line_ending: String,
    /// O original começava com BOM UTF-8?
    pub had_bom: bool,
    /// Codificação detectada na leitura (informativo, para o log).
    pub encoding: String,
    pub events: Vec<Event>,
}

impl SubtitleFile {
    /// Hash do conteúdo original — usado para saber se um checkpoint ainda serve.
    pub fn content_hash(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        for line in &self.lines {
            hasher.update(line.as_bytes());
            hasher.update(b"\n");
        }
        format!("{:x}", hasher.finalize())
    }
}

/// Lê o arquivo, resolve a codificação e extrai os eventos.
pub fn load_subtitle(path: &str) -> Result<SubtitleFile> {
    let path = PathBuf::from(path);
    let format = SubtitleFormat::from_extension(&path)?;
    let bytes = std::fs::read(&path)?;
    let (content, encoding, had_bom) = decode(&bytes);

    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<String> = content
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();

    let events = match format {
        SubtitleFormat::Srt | SubtitleFormat::Vtt => parse_cue_based(&lines),
        SubtitleFormat::Ass => parse_ass(&lines),
    };

    if events.is_empty() {
        return Err(SubLocError::EmptySubtitle);
    }

    Ok(SubtitleFile {
        format,
        path,
        lines,
        line_ending: line_ending.to_string(),
        had_bom,
        encoding,
        events,
    })
}

/// Decodifica os bytes para texto, tentando UTF-8 primeiro e caindo para detecção
/// automática (legendas antigas costumam vir em windows-1252 / latin-1).
pub fn decode(bytes: &[u8]) -> (String, String, bool) {
    // BOM UTF-8.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let text = String::from_utf8_lossy(&bytes[3..]).into_owned();
        return (text, "UTF-8 (BOM)".to_string(), true);
    }
    // BOM UTF-16.
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        let enc = if bytes[0] == 0xFF {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        let (text, _) = enc.decode_with_bom_removal(&bytes[2..]);
        return (text.into_owned(), enc.name().to_string(), false);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), "UTF-8".to_string(), false);
    }
    // Não é UTF-8 válido: deixa o chardetng adivinhar.
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let encoding = detector.guess(None, true);
    let (text, _, _) = encoding.decode(bytes);
    (text.into_owned(), encoding.name().to_string(), false)
}

/// Parser de `.srt` e `.vtt`: os dois são blocos separados por linha em branco, com uma
/// linha de tempo contendo `-->` e o texto logo abaixo. Cabeçalho `WEBVTT`, blocos
/// `NOTE`/`STYLE`/`REGION` e identificadores de cue são ignorados aqui de propósito —
/// eles não contêm `-->` e são copiados intactos na hora de escrever.
fn parse_cue_based(lines: &[String]) -> Vec<Event> {
    let mut events = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        if !lines[i].contains("-->") {
            i += 1;
            continue;
        }
        let (start, end) = split_timing(&lines[i]);
        let mut j = i + 1;
        while j < lines.len() && !lines[j].trim().is_empty() {
            j += 1;
        }
        if j > i + 1 {
            events.push(Event {
                id: events.len(),
                line_start: i + 1,
                line_end: j - 1,
                prefix: String::new(),
                text: lines[i + 1..j].join("\n"),
                start,
                end,
            });
        }
        i = j.max(i + 1);
    }
    events
}

fn split_timing(line: &str) -> (String, String) {
    match line.split_once("-->") {
        Some((a, b)) => (
            a.trim().to_string(),
            b.split_whitespace().next().unwrap_or("").to_string(),
        ),
        None => (String::new(), String::new()),
    }
}

/// Ordem padrão dos campos de `Dialogue:` quando a seção `[Events]` não declara uma
/// linha `Format:` (raro, mas acontece em arquivos montados na mão).
const ASS_DEFAULT_TEXT_INDEX: usize = 9;

/// Parser de `.ass`/`.ssa`: só as linhas `Dialogue:` dentro de `[Events]` interessam, e
/// dentro delas só a última coluna (`Text`). Linhas `Comment:` não aparecem em tela,
/// então não são traduzidas — gastariam cota à toa.
fn parse_ass(lines: &[String]) -> Vec<Event> {
    let mut events = Vec::new();
    let mut in_events = false;
    let mut text_index = ASS_DEFAULT_TEXT_INDEX;

    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(rest) = strip_prefix_ci(trimmed, "Format:") {
            if let Some(idx) = rest
                .split(',')
                .position(|f| f.trim().eq_ignore_ascii_case("Text"))
            {
                text_index = idx;
            }
            continue;
        }
        // `trim_start` em vez de `trim`: uma linha indentada continua sendo reconhecida,
        // e o texto segue sendo um sufixo de `line` — é disso que o cálculo do prefixo
        // logo abaixo depende.
        let Some(body) = strip_prefix_ci(line.trim_start(), "Dialogue:") else {
            continue;
        };

        // `splitn` deixa todas as vírgulas que estiverem dentro do texto intactas.
        let Some(text) = body.splitn(text_index + 1, ',').last() else {
            continue;
        };
        // `text` é um sufixo de `line`, então subtrair os tamanhos dá o prefixo em bytes.
        let prefix = line[..line.len() - text.len()].to_string();
        let fields: Vec<&str> = body.splitn(text_index + 1, ',').collect();

        events.push(Event {
            id: events.len(),
            line_start: i,
            line_end: i,
            prefix,
            text: text.to_string(),
            start: fields.get(1).map(|s| s.trim().to_string()).unwrap_or_default(),
            end: fields.get(2).map(|s| s.trim().to_string()).unwrap_or_default(),
        });
    }

    events
}

/// `str::strip_prefix` sem diferenciar maiúsculas de minúsculas (o ASS aceita as duas).
fn strip_prefix_ci<'x>(text: &'x str, prefix: &str) -> Option<&'x str> {
    if text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&text[prefix.len()..])
    } else {
        None
    }
}
