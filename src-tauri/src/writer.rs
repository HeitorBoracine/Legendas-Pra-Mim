// src-tauri/src/writer.rs
// Remontagem do arquivo final.
//
// O arquivo de saída é uma cópia byte a byte do original com uma única diferença: as
// linhas de texto das falas traduzidas. Cabeçalho, estilos, numeração, timestamps,
// comentários e qualquer seção que este app nem entenda saem exatamente como entraram.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::parser::{SubtitleFile, SubtitleFormat};

/// Caminho sugerido para a saída: `<nome original>.pt-br.<extensão original>`.
///
/// `dir` existe por causa dos arquivos compactados: a legenda foi extraída para uma pasta
/// interna do app, mas o resultado tem que sair ao lado do `.zip`/`.rar` que o usuário
/// arrastou, que é onde ele vai procurar.
pub fn suggest_output_path(source: &Path, suffix: &str, dir: Option<&Path>) -> PathBuf {
    let stem = source.file_stem().and_then(|s| s.to_str()).unwrap_or("legenda");
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("srt");
    let nome = format!("{stem}.{suffix}.{ext}");
    match dir {
        Some(dir) => dir.join(nome),
        None => source.with_file_name(nome),
    }
}

/// Escreve a legenda traduzida. `translations` mapeia o id do evento para o texto final
/// (com as tags já restauradas); eventos ausentes saem no idioma original.
pub fn write_subtitle(
    subtitle: &SubtitleFile,
    translations: &BTreeMap<usize, String>,
    output_path: &Path,
    write_bom: bool,
) -> Result<()> {
    let mut saida: Vec<String> = Vec::with_capacity(subtitle.lines.len());
    let mut linha = 0usize;

    // Qual evento começa em cada linha — os eventos já vêm em ordem de arquivo.
    let inicio: BTreeMap<usize, usize> =
        subtitle.events.iter().map(|e| (e.line_start, e.id)).collect();

    while linha < subtitle.lines.len() {
        let Some(&event_id) = inicio.get(&linha) else {
            saida.push(subtitle.lines[linha].clone());
            linha += 1;
            continue;
        };

        let event = &subtitle.events[event_id];
        let texto = translations
            .get(&event_id)
            .map(|t| sanitize(t, subtitle.format))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| event.text.clone());

        match subtitle.format {
            // No ASS a fala inteira vive numa linha só: prefixo original + texto novo.
            SubtitleFormat::Ass => saida.push(format!("{}{}", event.prefix, texto)),
            SubtitleFormat::Srt | SubtitleFormat::Vtt => {
                saida.extend(texto.split('\n').map(str::to_string));
            }
        }

        linha = event.line_end + 1;
    }

    let mut conteudo = saida.join(&subtitle.line_ending);
    if !conteudo.ends_with(&subtitle.line_ending) {
        conteudo.push_str(&subtitle.line_ending);
    }

    // UTF-8 sempre — é o que faz o acento aparecer certo em VLC, MPC-HC e TV.
    let mut bytes: Vec<u8> = Vec::with_capacity(conteudo.len() + 3);
    if write_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(conteudo.as_bytes());

    if let Some(pai) = output_path.parent() {
        std::fs::create_dir_all(pai)?;
    }
    std::fs::write(output_path, bytes)?;
    Ok(())
}

/// Ajusta o texto traduzido ao que o formato de saída aceita.
///
/// O modelo pode devolver uma quebra a mais ou uma linha em branco no meio da fala. No
/// SRT/VTT uma linha em branco ENCERRA o bloco — deixar passar partiria a legenda em
/// duas. No ASS, quebra de linha é `\N`, nunca uma quebra de verdade.
fn sanitize(texto: &str, format: SubtitleFormat) -> String {
    let normalizado = texto.replace("\r\n", "\n").replace('\r', "\n");

    match format {
        SubtitleFormat::Ass => normalizado.replace('\n', "\\N").trim().to_string(),
        SubtitleFormat::Srt | SubtitleFormat::Vtt => normalizado
            .split('\n')
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sugere_nome_de_saida() {
        let p = suggest_output_path(Path::new(r"C:\filmes\Duna (2021).srt"), "pt-br", None);
        assert_eq!(p.file_name().unwrap(), "Duna (2021).pt-br.srt");
        assert_eq!(p.parent().unwrap(), Path::new(r"C:\filmes"));
    }

    #[test]
    fn legenda_de_compactado_sai_ao_lado_do_compactado() {
        // A legenda foi extraída para dentro da pasta do app, mas o resultado precisa sair
        // na pasta de onde o usuário arrastou o .zip.
        let p = suggest_output_path(
            Path::new(r"C:\Users\x\AppData\extraidos\ab12cd34\Duna.srt"),
            "pt-br",
            Some(Path::new(r"D:\filmes")),
        );
        assert_eq!(p, PathBuf::from(r"D:\filmes\Duna.pt-br.srt"));
    }

    #[test]
    fn sanitize_srt_remove_linha_em_branco() {
        assert_eq!(sanitize("Primeira\n\n  Segunda  ", SubtitleFormat::Srt), "Primeira\nSegunda");
    }

    #[test]
    fn sanitize_ass_converte_quebra_em_barra_n() {
        assert_eq!(sanitize("Primeira\nSegunda", SubtitleFormat::Ass), r"Primeira\NSegunda");
    }
}
