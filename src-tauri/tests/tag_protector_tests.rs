// src-tauri/tests/tag_protector_tests.rs
// O critério de aceite mais importante do projeto: nenhuma tag de estilo, posição ou cor
// pode mudar por causa da tradução. Aqui o ciclo inteiro é simulado — proteger, "traduzir"
// (embaralhando o texto como um modelo faria), restaurar e gravar — e no fim o arquivo é
// comparado tag a tag com o original.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sublocalizer_lib::parser;
use sublocalizer_lib::tag_protector;
use sublocalizer_lib::writer;

fn fixture(nome: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(nome)
}

/// Todas as tags de um texto, na ordem em que aparecem.
fn tags_de(texto: &str) -> Vec<String> {
    tag_protector::protect(texto).tags
}

/// Imita um modelo de tradução: devolve o texto com as palavras trocadas, mantendo os
/// marcadores onde estavam.
fn traduzir_de_mentira(texto_protegido: &str) -> String {
    texto_protegido
        .split(' ')
        .map(|palavra| {
            if palavra.contains(tag_protector::PLACEHOLDER_OPEN) {
                palavra.to_string()
            } else {
                format!("«{palavra}»")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn ciclo_completo_no_ass_preserva_todas_as_tags() {
    let arquivo = parser::load_subtitle(fixture("sample.ass").to_str().unwrap()).expect("carrega");

    let mut traducoes = BTreeMap::new();
    for evento in &arquivo.events {
        let protegido = tag_protector::protect(&evento.text);
        // Fala sem texto (desenho vetorial) nunca deveria ir para o modelo.
        if !tag_protector::is_translatable(&evento.text, &protegido) {
            continue;
        }
        let (restaurado, perdidas) =
            tag_protector::restore(&traduzir_de_mentira(&protegido.text), &protegido.tags);
        assert_eq!(perdidas, 0, "nenhuma tag pode se perder em {}", evento.text);
        assert_eq!(
            tags_de(&restaurado),
            protegido.tags,
            "as tags mudaram de ordem ou de conteúdo"
        );
        traducoes.insert(evento.id, restaurado);
    }

    let destino = std::env::temp_dir().join("subloc-teste-tags.ass");
    writer::write_subtitle(&arquivo, &traducoes, &destino, false).expect("escrita");
    let saida = std::fs::read_to_string(&destino).expect("leitura");

    for tag in [
        r"{\i1}",
        r"{\i0}",
        r"{\an8}",
        r"{\c&H00D7FF&}",
        r"{\pos(960,540)\fad(200,200)}",
        r"\N",
    ] {
        assert!(saida.contains(tag), "tag {tag} sumiu do arquivo final");
    }

    // O desenho vetorial ficou exatamente como estava — nem foi traduzido.
    assert!(saida.contains(r"{\p1}m 0 0 l 100 0 100 100 0 100{\p0}"));
    assert!(!saida.contains("«m»"));
}

#[test]
fn ciclo_completo_no_srt_preserva_tags_e_quebras() {
    let arquivo = parser::load_subtitle(fixture("sample.srt").to_str().unwrap()).expect("carrega");

    let evento = &arquivo.events[1]; // duas linhas
    let protegido = tag_protector::protect(&evento.text);
    assert_eq!(protegido.tags, vec!["\n"], "a quebra de linha precisa ser protegida");

    let (restaurado, perdidas) =
        tag_protector::restore(&traduzir_de_mentira(&protegido.text), &protegido.tags);
    assert_eq!(perdidas, 0);
    assert_eq!(restaurado.lines().count(), 2);

    let italico = &arquivo.events[0];
    let protegido = tag_protector::protect(&italico.text);
    assert_eq!(protegido.tags, vec!["<i>", "</i>"]);
    assert!(!protegido.text.contains('<'), "a tag não pode vazar para o texto da IA");
}

#[test]
fn simbolo_musical_nao_vai_para_a_ia() {
    let texto = "♪♪";
    let protegido = tag_protector::protect(texto);
    assert!(!tag_protector::is_translatable(texto, &protegido));
}

#[test]
fn modelo_que_some_com_uma_tag_nao_corrompe_o_arquivo() {
    let original = r"{\an8}Bom dia\Na todos.";
    let protegido = tag_protector::protect(original);
    assert_eq!(protegido.tags.len(), 2);

    // O modelo devolveu só um dos dois marcadores.
    let (restaurado, perdidas) = tag_protector::restore("Bom dia a todos.⟦T1⟧", &protegido.tags);
    assert_eq!(perdidas, 1);
    assert_eq!(restaurado, r"Bom dia a todos.\N");
    assert!(!restaurado.contains('⟦'), "nenhum marcador pode sobrar no texto final");
}
