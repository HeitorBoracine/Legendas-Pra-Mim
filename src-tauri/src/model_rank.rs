// src-tauri/src/model_rank.rs
// Qual modelo da lista de um provedor serve para traduzir legenda.
//
// A lista crua que as APIs devolvem mistura tudo: transcritor de áudio, sintetizador de
// voz, gerador de imagem, classificador de segurança, modelo de código. Escolher um
// desses não dá erro bonito — dá lixo na legenda ou um 400 seco. E o usuário não tem como
// saber pelo nome.
//
// Aqui a lista é separada em três: o que nem entra (não faz tradução de texto de jeito
// nenhum), o que é recomendado, e o resto — que continua disponível, porque nenhuma
// heurística acerta sempre e esconder um modelo bom seria pior do que mostrar um ruim.

use crate::provider::ProviderKind;

/// Pedaços de nome que denunciam um modelo que não traduz texto. Escolher um destes não
/// é uma escolha ruim, é uma escolha impossível — então eles nem aparecem na lista.
const NAO_TRADUZ: [&str; 25] = [
    // Fala: transcrição e síntese
    "whisper", "tts", "speech", "voice", "orpheus", "transcribe", "audio",
    // Busca e ordenação
    "embed", "rerank",
    // Classificadores de segurança
    "guard", "safeguard", "moderation", "content-safety", "shield",
    // Imagem, vídeo e música
    "image", "imagen", "banana", "veo", "video", "lyria", "music", "dall-e",
    // Tarefas de agente que não são conversa
    "robotics", "computer-use", "deep-research",
];

/// Famílias generalistas com bom desempenho em tradução. Não é lista de permissão — só
/// empurra para cima o que tem histórico conhecido.
const FAMILIAS_GENERALISTAS: [&str; 14] = [
    "llama", "qwen", "gemma", "mistral", "mixtral", "deepseek", "gpt-oss", "kimi",
    "nemotron", "glm", "ling", "command", "gemini", "inkling",
];

/// Modelos de código: funcionam, mas localizar diálogo não é o forte deles.
const DE_CODIGO: [&str; 4] = ["code", "coder", "codestral", "laguna"];

/// Nomes que indicam um modelo pequeno demais para dar conta de localização com nuance.
const PEQUENOS: [&str; 5] = ["nano", "mini", "small", "xs", "tiny"];

/// Modelo com menos parâmetros que isto (em bilhões) não costuma dar conta de localizar
/// gíria e trocadilho sem escorregar.
const MINIMO_DE_BILHOES: f32 = 8.0;

const PREVIA: [&str; 3] = ["preview", "exp", "experimental"];

/// A marca aparece no nome, delimitada como a chamada pedir?
///
/// Comparar por pedaço de texto solto não serve, e os dois lados já morderam:
/// `mini` casa dentro de `ge-mini` (rejeitaria a família Gemini inteira) e dentro de
/// `mini-max` (rebaixaria o MiniMax a modelo minúsculo). Daí os dois modos abaixo.
fn casa(id: &str, marcas: &[&str], fim_livre: bool) -> bool {
    let id = id.to_lowercase();
    let bytes = id.as_bytes();

    marcas.iter().any(|marca| {
        id.match_indices(marca).any(|(inicio, _)| {
            let comeca_palavra = inicio == 0 || !bytes[inicio - 1].is_ascii_alphanumeric();
            let fim = inicio + marca.len();
            let termina_palavra = fim >= bytes.len() || !bytes[fim].is_ascii_alphanumeric();
            comeca_palavra && (fim_livre || termina_palavra)
        })
    })
}

/// A marca é uma palavra inteira do nome. É o modo certo para marcas que descrevem o
/// modelo — `mini` só significa "pequeno" quando é palavra sozinha.
fn contem(id: &str, marcas: &[&str]) -> bool {
    casa(id, marcas, false)
}

/// A marca começa uma palavra do nome, com o fim livre. É o modo certo para marcas de
/// categoria, que aparecem flexionadas: `embed` precisa casar com `text-embedding-004`.
fn categoria(id: &str, marcas: &[&str]) -> bool {
    casa(id, marcas, true)
}

/// Tamanho do modelo em bilhões de parâmetros, quando o nome informa (`27b`, `2.6b`).
///
/// Pega o maior número seguido de `b` no nome: em `gemma-4-26b-a4b`, o 26 é o tamanho e o
/// 4 é a parte ativa.
fn bilhoes_de_parametros(id: &str) -> Option<f32> {
    let id = id.to_lowercase();
    let bytes = id.as_bytes();
    let mut maior: Option<f32> = None;
    let mut numero = String::new();

    for (i, c) in id.char_indices() {
        if c.is_ascii_digit() || (c == '.' && !numero.is_empty()) {
            numero.push(c);
            continue;
        }
        if c == 'b' && !numero.is_empty() {
            let termina = i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_alphanumeric();
            if termina {
                if let Ok(valor) = numero.parse::<f32>() {
                    maior = Some(maior.map_or(valor, |m: f32| m.max(valor)));
                }
            }
        }
        numero.clear();
    }
    maior
}

/// Pequeno demais para localizar com nuance?
fn e_pequeno(id: &str) -> bool {
    contem(id, &PEQUENOS)
        || contem(id, &["lite"])
        || bilhoes_de_parametros(id).is_some_and(|b| b < MINIMO_DE_BILHOES)
}

/// O nome do modelo se declara gratuito?
///
/// É o último recurso, para provedores que não publicam preço na API. O OpenCode Zen é
/// assim: os modelos sem custo trazem `free` no próprio id (`mimo-v2.5-free`), e o
/// OpenRouter usa o sufixo `:free`. Errar para menos aqui custa um modelo escondido;
/// errar para mais custaria crédito do usuário — então a régua é apertada de propósito.
pub fn marcado_como_gratuito(id: &str) -> bool {
    contem(id, &["free"])
}

/// Este modelo é capaz de receber texto e devolver texto traduzido?
pub fn traduz_texto(id: &str) -> bool {
    !categoria(id, &NAO_TRADUZ)
}

/// Vale recomendar este modelo para traduzir legenda?
pub fn recomendado(kind: ProviderKind, id: &str) -> bool {
    if !traduz_texto(id) || contem(id, &DE_CODIGO) || e_pequeno(id) || contem(id, &PREVIA) {
        return false;
    }
    match kind {
        // No Gemini o que importa é ser da família Flash: a cota gratuita do Pro não
        // aguenta um filme.
        ProviderKind::Gemini => id.contains("flash"),
        _ => contem(id, &FAMILIAS_GENERALISTAS),
    }
}

/// Chave de ordenação: quanto menor, mais acima na lista.
///
/// A ordem é a mesma da recomendação, para o primeiro item da lista ser sempre o que o
/// app escolheria sozinho.
pub fn ordem(kind: ProviderKind, id: &str) -> (bool, bool, bool, bool, std::cmp::Reverse<u32>, usize) {
    (
        !recomendado(kind, id),
        contem(id, &DE_CODIGO),
        e_pequeno(id),
        contem(id, &PREVIA),
        // Versão mais nova primeiro; e, empatando, o apelido curto antes do instantâneo
        // datado, porque o apelido continua valendo quando sai a revisão seguinte.
        std::cmp::Reverse(versao(id)),
        id.len(),
    )
}

/// Versão embutida no nome, em décimos: `gemini-2.5-flash` → 25, `qwen3.8-27b` → 38.
pub fn versao(nome: &str) -> u32 {
    let mut digitos = String::new();
    for c in nome.chars() {
        if c.is_ascii_digit() || (c == '.' && !digitos.is_empty()) {
            digitos.push(c);
        } else if !digitos.is_empty() {
            break;
        }
    }

    digitos
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v < 100.0)
        .map(|v| (v * 10.0) as u32)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descarta_o_que_nao_traduz_texto() {
        for id in [
            "whisper-large-v3",
            "canopylabs/orpheus-v1-english",
            "meta-llama/llama-prompt-guard-2-22m",
            "openai/gpt-oss-safeguard-20b",
            "nvidia/nemotron-3.5-content-safety:free",
            "gemini-2.5-flash-image",
            "nano-banana-pro",
            "lyria-3.5",
            "gemini-3.5-transcribe",
            "gemini-2.5-flash-preview-tts",
            "text-embedding-004",
        ] {
            assert!(!traduz_texto(id), "{id} não deveria aparecer na lista");
        }
    }

    #[test]
    fn mantem_os_que_conversam() {
        for id in ["openai/gpt-oss-120b", "qwen/qwen3.8-27b", "gemini-3.8-flash", "google/gemma-4-31b:free"] {
            assert!(traduz_texto(id), "{id} deveria aparecer na lista");
        }
    }

    #[test]
    fn recomenda_generalistas_grandes_e_estaveis() {
        assert!(recomendado(ProviderKind::Groq, "openai/gpt-oss-120b"));
        assert!(recomendado(ProviderKind::Groq, "qwen/qwen3.8-27b"));
        assert!(recomendado(ProviderKind::OpenRouter, "google/gemma-4-31b:free"));
        assert!(recomendado(ProviderKind::Gemini, "gemini-3.8-flash"));
    }

    #[test]
    fn nao_recomenda_codigo_minusculo_nem_previa() {
        assert!(!recomendado(ProviderKind::OpenRouter, "cohere/north-mini-code:free"));
        assert!(!recomendado(ProviderKind::OpenRouter, "liquidai/lfm2.5-2.6b:free"));
        assert!(!recomendado(ProviderKind::Gemini, "gemini-3-flash-preview"));
        assert!(!recomendado(ProviderKind::Gemini, "gemini-3.5-flash-lite"));
    }

    #[test]
    fn no_gemini_so_flash_e_recomendado() {
        assert!(recomendado(ProviderKind::Gemini, "gemini-3.6-flash"));
        assert!(!recomendado(ProviderKind::Gemini, "gemini-2.5-pro"));
    }

    #[test]
    fn modelo_arabe_de_7b_nao_vai_para_o_topo() {
        // Era o que o app selecionava sozinho no Groq, só por vir primeiro em ordem
        // alfabética.
        assert!(!recomendado(ProviderKind::Groq, "allam-2-7b"));
    }

    #[test]
    fn ordena_recomendado_antes_do_resto() {
        let mut ids = [
            "allam-2-7b",
            "cohere/north-mini-code:free",
            "openai/gpt-oss-120b",
            "qwen/qwen3.8-27b",
        ];
        ids.sort_by_key(|id| ordem(ProviderKind::Groq, id));
        assert_eq!(ids[0], "qwen/qwen3.8-27b", "versão mais nova entre os recomendados");
        assert!(recomendado(ProviderKind::Groq, ids[1]));
        assert!(!recomendado(ProviderKind::Groq, ids[2]));
    }

    #[test]
    fn marca_so_conta_no_comeco_de_uma_palavra() {
        // O caso que quebrou na prática: "mini" dentro de "gemini".
        assert!(recomendado(ProviderKind::Gemini, "gemini-3.6-flash"));
        assert!(!recomendado(ProviderKind::OpenRouter, "nex-agi/nex-n2.5-mini:free"));
        // E o oposto: a marca precisa pegar as variações da palavra.
        assert!(!traduz_texto("text-embedding-004"));
        assert!(!traduz_texto("gemini-3.5-transcribe"));
    }

    #[test]
    fn nome_que_comeca_com_marca_nao_e_confundido() {
        // MiniMax começa com "mini", mas é um modelo grande — não pode ser rebaixado.
        assert!(!e_pequeno("minimax/minimax-m2.5:free"));
        assert!(traduz_texto("minimax/minimax-m2.5:free"));
        // E o "mini" de verdade continua sendo pego.
        assert!(e_pequeno("nex-agi/nex-n2.5-mini:free"));
    }

    #[test]
    fn le_o_tamanho_do_modelo_pelo_nome() {
        assert_eq!(bilhoes_de_parametros("openai/gpt-oss-120b"), Some(120.0));
        assert_eq!(bilhoes_de_parametros("liquidai/lfm2.5-2.6b:free"), Some(2.6));
        // Em "26b-a4b", 26 é o tamanho e 4 é só a parte ativa.
        assert_eq!(bilhoes_de_parametros("google/gemma-4-26b-a4b-it:free"), Some(26.0));
        assert_eq!(bilhoes_de_parametros("gemini-3.6-flash"), None);
    }

    #[test]
    fn modelo_de_poucos_bilhoes_nao_e_recomendado() {
        assert!(e_pequeno("allam-2-7b"));
        assert!(e_pequeno("liquidai/lfm2.5-2.6b:free"));
        assert!(!e_pequeno("openai/gpt-oss-120b"));
        assert!(!e_pequeno("qwen/qwen3.8-27b"));
    }

    #[test]
    fn le_a_versao_do_nome() {
        assert_eq!(versao("gemini-2.5-flash"), 25);
        assert_eq!(versao("gemini-3-flash"), 30);
        assert_eq!(versao("qwen/qwen3.8-27b"), 38);
        assert_eq!(versao("gpt-oss-120b"), 0, "sem número de versão no começo do nome");
    }
}
