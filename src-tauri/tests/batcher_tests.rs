// src-tauri/tests/batcher_tests.rs
// O agrupamento em lotes é onde uma fala pode silenciosamente sumir. Estes testes
// garantem que tudo que entra volta a sair, na ordem certa e sem duplicar.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use sublocalizer_lib::batcher;
use sublocalizer_lib::parser;

fn fixture(nome: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(nome)
}

fn eventos(nome: &str) -> Vec<parser::Event> {
    parser::load_subtitle(fixture(nome).to_str().unwrap()).expect("carrega").events
}

#[test]
fn separa_o_que_nao_tem_texto_a_traduzir() {
    let preparados = batcher::prepare(&eventos("sample.ass"), &|_| false);

    // O desenho vetorial é o único evento sem texto de verdade neste arquivo.
    assert_eq!(preparados.skipped.len(), 1);
    assert_eq!(preparados.items.len(), 5);
    assert!(preparados.items.iter().all(|i| !i.text.is_empty()));
}

#[test]
fn pula_o_que_ja_foi_traduzido_numa_retomada() {
    let eventos = eventos("sample.srt");
    let ja_feitos: HashSet<usize> = [0usize, 1].into_iter().collect();
    let preparados = batcher::prepare(&eventos, &|id| ja_feitos.contains(&id));

    // 5 falas: 2 já traduzidas, 1 é só símbolo musical.
    assert_eq!(preparados.items.len(), 2);
    assert!(preparados.items.iter().all(|i| !ja_feitos.contains(&i.event_id)));
}

#[test]
fn as_tags_viajam_junto_com_a_fala() {
    let preparados = batcher::prepare(&eventos("sample.srt"), &|_| false);
    let primeiro = &preparados.items[0];

    assert_eq!(primeiro.tags, vec!["<i>", "</i>"]);
    assert!(!primeiro.text.contains("<i>"), "a IA não pode receber a tag crua");
}

#[test]
fn todo_evento_traduzivel_entra_em_exatamente_um_lote() {
    let preparados = batcher::prepare(&eventos("sample.ass"), &|_| false);
    let lotes = batcher::build_batches(&preparados.items, 2, 100_000);

    let ids: Vec<usize> = lotes.iter().flat_map(|l| l.items.iter().map(|i| i.event_id)).collect();
    let unicos: HashSet<usize> = ids.iter().copied().collect();

    assert_eq!(ids.len(), preparados.items.len(), "algum evento se perdeu ou duplicou");
    assert_eq!(unicos.len(), ids.len(), "algum evento entrou em dois lotes");
    assert!(ids.windows(2).all(|p| p[0] < p[1]), "a ordem do arquivo precisa ser mantida");
}

#[test]
fn os_indices_dos_lotes_sao_sequenciais() {
    let preparados = batcher::prepare(&eventos("sample.ass"), &|_| false);
    let lotes = batcher::build_batches(&preparados.items, 2, 100_000);

    let indices: Vec<usize> = lotes.iter().map(|l| l.index).collect();
    assert_eq!(indices, (0..lotes.len()).collect::<Vec<_>>());
}
