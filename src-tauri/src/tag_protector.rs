// src-tauri/src/tag_protector.rs
// Proteção da formatação da legenda.
//
// A IA nunca vê sintaxe de legenda. Antes de enviar uma fala, toda marcação inline
// (blocos de override do ASS, tags estilo HTML, quebras de linha) sai do texto e vira um
// marcador neutro `⟦T0⟧`, `⟦T1⟧`… Depois da tradução, os marcadores voltam a ser a tag
// original. Se o modelo inventar, apagar ou bagunçar qualquer coisa, o estrago fica
// contido no texto — a estrutura do arquivo não tem como quebrar.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

/// Delimitadores dos marcadores. São os colchetes matemáticos brancos (U+27E6/U+27E7):
/// não aparecem em legenda nenhuma e nenhum modelo os traduz por engano.
pub const PLACEHOLDER_OPEN: char = '\u{27E6}';
pub const PLACEHOLDER_CLOSE: char = '\u{27E7}';

/// Texto de uma fala pronto para ir à IA, com as tags originais guardadas ao lado.
#[derive(Debug, Clone)]
pub struct Protected {
    /// Texto com os marcadores no lugar das tags.
    pub text: String,
    /// Tags originais, na ordem em que apareciam (índice = número do marcador).
    pub tags: Vec<String>,
}

/// Tudo que precisa sobreviver intacto:
/// - `{...}`  bloco de override do ASS: `{\an8}`, `{\i1}`, `{\c&HFFFFFF&}`, `{\pos(9,4)}`
/// - `<...>`  tag estilo HTML do SRT/VTT: `<i>`, `</i>`, `<font color="#ff0">`, `<v Ana>`
/// - `\N` `\n` `\h`  quebra de linha e espaço rígido do ASS
/// - quebra de linha de verdade (SRT/VTT) — protegida para o modelo não achatar a
///   legenda numa linha só nem remontar as quebras de um jeito que estoure a tela
const TAG_PATTERN: &str = r"\{[^{}]*\}|</?[A-Za-z][^<>]*>|\\[NnHh]|\r?\n";

fn tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(TAG_PATTERN).expect("TAG_PATTERN é uma regex válida"))
}

/// Reconhece os marcadores na volta. A primeira alternativa é a forma correta; as
/// outras existem porque o modelo às vezes entrega `[T3]`, `⟦ t3 ⟧` ou perde um dos
/// colchetes. Formas com `⟦`/`⟧` são aceitas mesmo pela metade — esses caracteres nunca
/// aparecem em texto de verdade, então não há risco de confundir com diálogo.
const RESTORE_PATTERN: &str = concat!(
    r"(?i)",
    r"\x{27E6}\s*T\s*(\d{1,4})\s*\x{27E7}",
    r"|[\[\(<\{\x{3010}]\s*T\s*(\d{1,4})\s*[\]\)>\}\x{3011}]",
    r"|\x{27E6}\s*T\s*(\d{1,4})",
    r"|T\s*(\d{1,4})\s*\x{27E7}",
);

fn restore_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(RESTORE_PATTERN).expect("RESTORE_PATTERN é uma regex válida"))
}

/// Comandos de desenho vetorial do ASS. O "texto" de uma fala em modo desenho é uma
/// lista de coordenadas (`m 0 0 l 100 0 ...`), não diálogo — mandar isso para a IA só
/// gastaria cota e arriscaria estragar o desenho.
fn drawing_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\\p[1-9]").expect("regex de desenho válida"))
}

/// Troca toda a marcação inline por marcadores neutros.
pub fn protect(text: &str) -> Protected {
    let mut tags: Vec<String> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;

    for m in tag_regex().find_iter(text) {
        out.push_str(&text[last..m.start()]);
        out.push_str(&placeholder(tags.len()));
        tags.push(m.as_str().to_string());
        last = m.end();
    }
    out.push_str(&text[last..]);

    Protected { text: out, tags }
}

/// Devolve as tags originais para o texto traduzido.
///
/// Retorna o texto restaurado e quantas tags o modelo deixou cair. Tag perdida degrada
/// só a formatação daquela fala (perde um itálico, junta duas linhas) e nunca corrompe o
/// arquivo, então o pipeline segue em frente e apenas registra o aviso no log.
pub fn restore(translated: &str, tags: &[String]) -> (String, usize) {
    let mut used: HashSet<usize> = HashSet::new();

    let result = restore_regex().replace_all(translated, |caps: &regex::Captures| {
        let index = (1..=4)
            .filter_map(|g| caps.get(g))
            .find_map(|m| m.as_str().parse::<usize>().ok());

        match index.and_then(|i| tags.get(i).map(|t| (i, t))) {
            Some((i, tag)) => {
                used.insert(i);
                tag.clone()
            }
            // Marcador que não corresponde a tag nenhuma (o modelo inventou): some com ele,
            // é melhor perder a formatação do que deixar `⟦T9⟧` aparecendo na tela.
            None => String::new(),
        }
    });

    (result.into_owned(), tags.len() - used.len())
}

/// O marcador de índice `i`.
pub fn placeholder(index: usize) -> String {
    format!("{PLACEHOLDER_OPEN}T{index}{PLACEHOLDER_CLOSE}")
}

/// Vale a pena mandar esta fala para a IA?
///
/// Não vale quando, tirados os marcadores, não sobra nenhuma letra ou dígito (fala só de
/// formatação, hífen solto, símbolo musical) ou quando é um desenho vetorial do ASS.
pub fn is_translatable(original: &str, protected: &Protected) -> bool {
    if drawing_regex().is_match(original) {
        return false;
    }
    let stripped = restore_regex().replace_all(&protected.text, "");
    stripped.chars().any(|c| c.is_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_sem_tag_passa_intacto() {
        let p = protect("Onde você estava ontem à noite?");
        assert_eq!(p.text, "Onde você estava ontem à noite?");
        assert!(p.tags.is_empty());
    }

    #[test]
    fn protege_e_restaura_tag_ass() {
        let original = r"{\an8}{\i1}Bom dia, Nova York.{\i0}";
        let p = protect(original);
        assert_eq!(p.tags.len(), 3);
        assert_eq!(p.text, "⟦T0⟧⟦T1⟧Bom dia, Nova York.⟦T2⟧");

        let (restaurado, perdidas) = restore(&p.text, &p.tags);
        assert_eq!(restaurado, original);
        assert_eq!(perdidas, 0);
    }

    #[test]
    fn protege_quebra_de_linha_real() {
        let p = protect("Primeira linha\nSegunda linha");
        assert_eq!(p.tags, vec!["\n"]);
        let (restaurado, _) = restore(&p.text, &p.tags);
        assert_eq!(restaurado, "Primeira linha\nSegunda linha");
    }

    #[test]
    fn aceita_marcador_deformado_pelo_modelo() {
        let tags = vec!["<i>".to_string(), "</i>".to_string()];
        let (restaurado, perdidas) = restore("[T0]Corre![t1]", &tags);
        assert_eq!(restaurado, "<i>Corre!</i>");
        assert_eq!(perdidas, 0);
    }

    #[test]
    fn conta_tag_perdida_sem_falhar() {
        let tags = vec!["<i>".to_string(), "</i>".to_string()];
        let (restaurado, perdidas) = restore("Corre!", &tags);
        assert_eq!(restaurado, "Corre!");
        assert_eq!(perdidas, 2);
    }

    #[test]
    fn descarta_marcador_inventado() {
        let tags = vec!["<i>".to_string()];
        let (restaurado, _) = restore("⟦T0⟧Oi⟦T7⟧", &tags);
        assert_eq!(restaurado, "<i>Oi");
    }

    #[test]
    fn fala_so_de_formatacao_nao_e_traduzivel() {
        let original = r"{\pos(120,400)}";
        let p = protect(original);
        assert!(!is_translatable(original, &p));
    }

    #[test]
    fn desenho_vetorial_nao_e_traduzivel() {
        let original = r"{\p1}m 0 0 l 100 0 100 100 0 100{\p0}";
        let p = protect(original);
        assert!(!is_translatable(original, &p));
    }

    #[test]
    fn tags_aninhadas_e_multiplas_no_mesmo_evento() {
        let original = r##"<i>Ela disse <font color="#ff0000">corre</font> e sumiu.</i>"##;
        let p = protect(original);
        assert_eq!(p.tags.len(), 4);
        let (restaurado, perdidas) = restore(&p.text, &p.tags);
        assert_eq!(restaurado, original);
        assert_eq!(perdidas, 0);
    }
}
