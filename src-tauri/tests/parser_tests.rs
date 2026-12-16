// src-tauri/tests/parser_tests.rs
// Testes de ponta a ponta do que mais importa no app: ler um arquivo de legenda de
// verdade, trocar só o texto e escrever de volta sem perder nada da estrutura.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sublocalizer_lib::parser::{self, SubtitleFormat};
use sublocalizer_lib::writer;

fn fixture(nome: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(nome)
}

fn carregar(nome: &str) -> parser::SubtitleFile {
    parser::load_subtitle(fixture(nome).to_str().expect("caminho utf-8"))
        .unwrap_or_else(|e| panic!("falha ao carregar {nome}: {e}"))
}

/// Traduz "de mentira": prefixa cada fala, preservando o que veio.
fn traducao_falsa(arquivo: &parser::SubtitleFile) -> BTreeMap<usize, String> {
    arquivo
        .events
        .iter()
        .map(|e| (e.id, format!("[PT] {}", e.text)))
        .collect()
}

fn escrever_em_temp(
    arquivo: &parser::SubtitleFile,
    traducoes: &BTreeMap<usize, String>,
    nome: &str,
) -> String {
    let destino = std::env::temp_dir().join(format!("subloc-teste-{nome}"));
    writer::write_subtitle(arquivo, traducoes, &destino, false).expect("escrita deve funcionar");
    std::fs::read_to_string(&destino).expect("arquivo gerado deve ser legível")
}

#[test]
fn srt_extrai_todas_as_falas() {
    let arquivo = carregar("sample.srt");
    assert_eq!(arquivo.format, SubtitleFormat::Srt);
    assert_eq!(arquivo.events.len(), 5);
    assert_eq!(arquivo.events[1].text, "Hey! Get back here,\nyou little thief!");
    assert_eq!(arquivo.events[0].start, "00:00:01,000");
    assert_eq!(arquivo.events[0].end, "00:00:03,500");
    // Fala em outro idioma no meio do arquivo entra normalmente na lista.
    assert_eq!(arquivo.events[3].text, "おはようございます。");
}

#[test]
fn srt_preserva_numeracao_e_timestamps() {
    let arquivo = carregar("sample.srt");
    let saida = escrever_em_temp(&arquivo, &traducao_falsa(&arquivo), "numeracao.srt");

    for linha in ["1", "2", "3", "4", "5"] {
        assert!(saida.lines().any(|l| l == linha), "bloco {linha} sumiu");
    }
    assert!(saida.contains("00:00:04,000 --> 00:00:06,200"));
    assert_eq!(saida.matches("-->").count(), 5);
    // Só o texto mudou.
    assert!(saida.contains("[PT] <i>Previously on the show...</i>"));
}

#[test]
fn srt_sem_traducao_mantem_o_texto_original() {
    let arquivo = carregar("sample.srt");
    let saida = escrever_em_temp(&arquivo, &BTreeMap::new(), "sem-traducao.srt");
    let original = std::fs::read_to_string(fixture("sample.srt")).expect("fixture legível");
    assert_eq!(saida.trim_end(), original.trim_end());
}

#[test]
fn srt_traducao_multilinha_nao_quebra_o_bloco() {
    let arquivo = carregar("sample.srt");
    let mut traducoes = BTreeMap::new();
    // O modelo devolveu uma linha em branco no meio: no SRT isso encerraria o bloco.
    traducoes.insert(1, "Ei! Volta aqui,\n\nseu ladrãozinho!".to_string());
    let saida = escrever_em_temp(&arquivo, &traducoes, "multilinha.srt");

    assert!(saida.contains("Ei! Volta aqui,\nseu ladrãozinho!"));
    assert_eq!(saida.matches("-->").count(), 5);
}

#[test]
fn ass_le_apenas_o_campo_text_dos_dialogue() {
    let arquivo = carregar("sample.ass");
    assert_eq!(arquivo.format, SubtitleFormat::Ass);
    // 6 `Dialogue:` — a linha `Comment:` não conta.
    assert_eq!(arquivo.events.len(), 6);
    assert_eq!(arquivo.events[0].text, r"{\i1}Where do you think you're going?{\i0}");
    assert_eq!(arquivo.events[0].start, "0:00:01.00");
    // Vírgulas dentro do texto continuam no texto, não viram novos campos.
    assert_eq!(arquivo.events[5].text, "Hey, this line has, commas, in it!");
}

#[test]
fn ass_preserva_cabecalho_estilos_e_comentarios() {
    let arquivo = carregar("sample.ass");
    let saida = escrever_em_temp(&arquivo, &traducao_falsa(&arquivo), "estilos.ass");

    for trecho in [
        "[Script Info]",
        "[V4+ Styles]",
        "Style: Default,Arial,72,&H00FFFFFF",
        "Style: Placa,Arial,54,&H00FFD700",
        "[Events]",
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text",
        "Comment: 0,0:00:12.00,0:00:13.00,Default,,0,0,0,,Esta linha é um comentário",
        "; Arquivo de teste do SubLocalizer",
    ] {
        assert!(saida.contains(trecho), "sumiu do arquivo final: {trecho}");
    }

    // Cada fala continua numa linha só, com todos os campos antes do texto intactos.
    assert!(saida.contains(r"Dialogue: 0,0:00:01.00,0:00:03.50,Default,Aki,0,0,0,,[PT] {\i1}"));
    assert_eq!(saida.lines().filter(|l| l.starts_with("Dialogue:")).count(), 6);
}

#[test]
fn ass_quebra_de_linha_traduzida_vira_barra_n() {
    let arquivo = carregar("sample.ass");
    let mut traducoes = BTreeMap::new();
    traducoes.insert(2, "Espera aí!\nNão corro tão rápido, cara.".to_string());
    let saida = escrever_em_temp(&arquivo, &traducoes, "quebra.ass");

    assert!(saida.contains(r"Espera aí!\NNão corro tão rápido, cara."));
    // Nenhuma linha `Dialogue:` pode ter virado duas.
    assert_eq!(saida.lines().filter(|l| l.starts_with("Dialogue:")).count(), 6);
}

#[test]
fn vtt_preserva_cabecalho_notas_e_estilos() {
    let arquivo = carregar("sample.vtt");
    assert_eq!(arquivo.format, SubtitleFormat::Vtt);
    assert_eq!(arquivo.events.len(), 2);

    let saida = escrever_em_temp(&arquivo, &traducao_falsa(&arquivo), "cabecalho.vtt");
    for trecho in [
        "WEBVTT - Episódio piloto",
        "NOTE",
        "Este bloco de nota não pode ser traduzido nem perdido.",
        "STYLE",
        "::cue {",
        "cue-1",
        "00:00:01.000 --> 00:00:03.500 line:90% align:middle",
    ] {
        assert!(saida.contains(trecho), "sumiu do arquivo final: {trecho}");
    }
}

#[test]
fn arquivo_em_windows_1252_e_lido_e_gravado_em_utf8() {
    // Mesmo conteúdo, mas com os acentos em windows-1252 — como vêm muitas legendas antigas.
    let conteudo = "1\r\n00:00:01,000 --> 00:00:02,000\r\nEntão você não está aí?\r\n";
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(conteudo);
    let origem = std::env::temp_dir().join("subloc-teste-latin1.srt");
    std::fs::write(&origem, &bytes[..]).expect("gravação da fixture");

    let arquivo = parser::load_subtitle(origem.to_str().unwrap()).expect("deve carregar");
    assert_eq!(arquivo.events[0].text, "Então você não está aí?");
    assert_eq!(arquivo.line_ending, "\r\n");

    let destino = std::env::temp_dir().join("subloc-teste-latin1-saida.srt");
    writer::write_subtitle(&arquivo, &traducao_falsa(&arquivo), &destino, false).expect("escrita");

    let gravado = std::fs::read(&destino).expect("leitura do gerado");
    // Saída sempre UTF-8 válido, sem BOM por padrão.
    let texto = std::str::from_utf8(&gravado).expect("saída deve ser UTF-8 válido");
    assert!(!gravado.starts_with(&[0xEF, 0xBB, 0xBF]));
    assert!(texto.contains("Então você não está aí?"));
}

#[test]
fn opcao_de_bom_grava_o_bom() {
    let arquivo = carregar("sample.srt");
    let destino = std::env::temp_dir().join("subloc-teste-bom.srt");
    writer::write_subtitle(&arquivo, &BTreeMap::new(), &destino, true).expect("escrita");
    let bytes = std::fs::read(&destino).expect("leitura");
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
}

#[test]
fn ass_com_linhas_indentadas_e_sem_format_ainda_e_lido() {
    // Arquivo montado na mão: sem a linha `Format:` em `[Events]` e com indentação.
    let conteudo = "[Events]\n  Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Get out of here!\n";
    let origem = std::env::temp_dir().join("subloc-teste-indentado.ass");
    std::fs::write(&origem, conteudo).expect("gravação da fixture");

    let arquivo = parser::load_subtitle(origem.to_str().unwrap()).expect("deve carregar");
    assert_eq!(arquivo.events.len(), 1);
    assert_eq!(arquivo.events[0].text, "Get out of here!");

    let mut traducoes = BTreeMap::new();
    traducoes.insert(0, "Cai fora daqui!".to_string());
    let destino = std::env::temp_dir().join("subloc-teste-indentado-saida.ass");
    writer::write_subtitle(&arquivo, &traducoes, &destino, false).expect("escrita");

    let saida = std::fs::read_to_string(&destino).expect("leitura");
    // A indentação e todos os campos anteriores ao texto continuam onde estavam.
    assert!(saida.contains("  Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Cai fora daqui!"));
}

#[test]
fn extensao_desconhecida_e_recusada() {
    let erro = parser::load_subtitle("filme.mkv").expect_err("deve recusar");
    assert_eq!(erro.code(), "unsupported_format");
}
