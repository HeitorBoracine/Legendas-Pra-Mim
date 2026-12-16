// src-tauri/tests/archive_tests.rs
// Extração de legendas de dentro de arquivos compactados.
//
// Os fixtures de ZIP e 7z são montados aqui mesmo, na hora, para o teste não depender de
// nenhum binário instalado na máquina. O `.rar` é um arquivo versionado: não existe
// compactador de RAR em Rust, então ele foi gerado uma vez e ficou junto dos testes.

use std::fs;
use std::path::{Path, PathBuf};

use sublocalizer_lib::archive;

fn fixture(nome: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(nome)
}

fn pasta_limpa(nome: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(nome);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("pasta de teste");
    dir
}

/// Nomes dos arquivos extraídos, em ordem, para comparar sem depender do caminho completo.
fn nomes(caminhos: &[PathBuf]) -> Vec<String> {
    caminhos
        .iter()
        .map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string())
        .collect()
}

/// Mesmo conteúdo dos fixtures soltos, mas dentro de pastas e acompanhado de lixo que não
/// pode ser extraído: duas legendas de mesmo nome em pastas diferentes, uma terceira em
/// outro formato, e um `.txt` que não é legenda.
fn conteudo_do_pacote() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("pt/Filme.srt", fs::read(fixture("sample.srt")).expect("fixture srt")),
        ("en/Filme.srt", fs::read(fixture("sample.srt")).expect("fixture srt")),
        ("Extra.ass", fs::read(fixture("sample.ass")).expect("fixture ass")),
        ("leia-me.txt", b"Isto nao e legenda.".to_vec()),
    ]
}

fn montar_zip(destino: &Path) -> PathBuf {
    use std::io::Write;

    let caminho = destino.join("pacote.zip");
    let arquivo = fs::File::create(&caminho).expect("cria zip");
    let mut zip = zip::ZipWriter::new(arquivo);

    for (nome, conteudo) in conteudo_do_pacote() {
        zip.start_file(nome, zip::write::SimpleFileOptions::default())
            .expect("entrada do zip");
        zip.write_all(&conteudo).expect("grava entrada");
    }
    zip.finish().expect("fecha zip");
    caminho
}

fn montar_7z(destino: &Path) -> PathBuf {
    let bruto = destino.join("origem");
    for (nome, conteudo) in conteudo_do_pacote() {
        let alvo = bruto.join(nome);
        fs::create_dir_all(alvo.parent().expect("pasta")).expect("cria pasta");
        fs::write(&alvo, conteudo).expect("grava arquivo");
    }

    let caminho = destino.join("pacote.7z");
    sevenz_rust::compress_to_path(&bruto, &caminho).expect("compacta 7z");
    caminho
}

/// O que todo formato tem que entregar: as três legendas, nenhum arquivo que não seja
/// legenda, e as duas de mesmo nome sem uma sobrescrever a outra.
fn conferir_extracao(extraidos: &[PathBuf]) {
    assert_eq!(extraidos.len(), 3, "esperava 3 legendas, veio {:?}", nomes(extraidos));

    let nomes = nomes(extraidos);
    assert!(nomes.contains(&"Extra.ass".to_string()));
    assert!(nomes.contains(&"Filme.srt".to_string()));
    assert!(
        nomes.contains(&"Filme (2).srt".to_string()),
        "as duas legendas de mesmo nome precisam sobreviver: {nomes:?}"
    );
    assert!(
        !nomes.iter().any(|n| n.ends_with(".txt")),
        "arquivo que não é legenda não pode ser extraído: {nomes:?}"
    );

    for caminho in extraidos {
        assert!(caminho.exists(), "{} deveria existir em disco", caminho.display());
        let conteudo = fs::read_to_string(caminho).expect("legenda legível");
        assert!(!conteudo.trim().is_empty(), "legenda extraída veio vazia");
    }
}

#[test]
fn extrai_legendas_de_zip() {
    let dir = pasta_limpa("subloc-teste-zip");
    let pacote = montar_zip(&dir);
    let extraidos = archive::extract_subtitles(&pacote, &dir.join("saida")).expect("extrai zip");
    conferir_extracao(&extraidos);
}

#[test]
fn extrai_legendas_de_7z() {
    let dir = pasta_limpa("subloc-teste-7z");
    let pacote = montar_7z(&dir);
    let extraidos = archive::extract_subtitles(&pacote, &dir.join("saida")).expect("extrai 7z");
    conferir_extracao(&extraidos);
}

#[test]
fn extrai_legendas_de_rar() {
    let dir = pasta_limpa("subloc-teste-rar");
    let extraidos =
        archive::extract_subtitles(&fixture("pacote.rar"), &dir.join("saida")).expect("extrai rar");
    conferir_extracao(&extraidos);
}

#[test]
fn a_legenda_extraida_continua_sendo_lida_normalmente() {
    let dir = pasta_limpa("subloc-teste-zip-parser");
    let pacote = montar_zip(&dir);
    let extraidos = archive::extract_subtitles(&pacote, &dir.join("saida")).expect("extrai");

    let srt = extraidos
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "srt"))
        .expect("um .srt entre os extraídos");

    let legenda = sublocalizer_lib::parser::load_subtitle(&srt.to_string_lossy()).expect("carrega");
    assert_eq!(legenda.events.len(), 5);
}

#[test]
fn abrir_de_novo_nao_acumula_sobras_da_vez_anterior() {
    let dir = pasta_limpa("subloc-teste-reextracao");
    let pacote = montar_zip(&dir);
    let saida = dir.join("saida");

    archive::extract_subtitles(&pacote, &saida).expect("primeira extração");
    fs::write(saida.join("Sobra.srt"), "1\n00:00:01,000 --> 00:00:02,000\nlixo\n").expect("sobra");

    let extraidos = archive::extract_subtitles(&pacote, &saida).expect("segunda extração");
    conferir_extracao(&extraidos);
    assert!(
        !saida.join("Sobra.srt").exists(),
        "a extração anterior precisa ser limpa, senão a lista mostrada na tela mente"
    );
}

#[test]
fn arquivo_sem_legenda_nenhuma_e_reportado() {
    use std::io::Write;

    let dir = pasta_limpa("subloc-teste-zip-vazio");
    let caminho = dir.join("so-lixo.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&caminho).expect("cria zip"));
    zip.start_file("leia-me.txt", zip::write::SimpleFileOptions::default())
        .expect("entrada");
    zip.write_all(b"nada aqui").expect("grava");
    zip.finish().expect("fecha");

    let extraidos = archive::extract_subtitles(&caminho, &dir.join("saida")).expect("extrai");
    assert!(extraidos.is_empty());
}
