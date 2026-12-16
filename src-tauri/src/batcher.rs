// src-tauri/src/batcher.rs
// Agrupamento das falas em lotes.
//
// Cada chamada à API leva um lote. Lotes grandes gastam menos requisições (importante
// com o limite por minuto da camada gratuita), lotes pequenos reduzem o estrago quando
// uma resposta vem ruim. O equilíbrio fica em `AppConfig::batch_size`, com um teto de
// segurança em tokens estimados para nunca estourar a janela de contexto.

use crate::parser::Event;
use crate::tag_protector::{self, Protected};

/// Uma fala dentro de um lote.
#[derive(Debug, Clone)]
pub struct BatchItem {
    /// Índice do evento no arquivo — a chave usada no checkpoint e na escrita final.
    pub event_id: usize,
    /// Numeração local dentro do lote (1, 2, 3…). É o `id` que a IA recebe e devolve:
    /// números curtos gastam menos tokens e simplificam a conferência da resposta.
    pub local_id: usize,
    /// Texto com os marcadores no lugar das tags.
    pub text: String,
    /// Tags originais desta fala, para restaurar depois.
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Batch {
    pub index: usize,
    pub items: Vec<BatchItem>,
}

/// Falas separadas entre "vai para a IA" e "sai como entrou".
#[derive(Debug, Default)]
pub struct PreparedEvents {
    pub items: Vec<BatchItem>,
    /// Eventos que não têm nada a traduzir (só formatação, desenho vetorial, símbolos).
    pub skipped: Vec<usize>,
}

/// Protege as tags de cada evento e descarta o que não tem texto para traduzir.
pub fn prepare(events: &[Event], already_done: &dyn Fn(usize) -> bool) -> PreparedEvents {
    let mut prepared = PreparedEvents::default();

    for event in events {
        if already_done(event.id) {
            continue;
        }
        let protected: Protected = tag_protector::protect(&event.text);
        if !tag_protector::is_translatable(&event.text, &protected) {
            prepared.skipped.push(event.id);
            continue;
        }
        prepared.items.push(BatchItem {
            event_id: event.id,
            local_id: 0, // definido em `build_batches`, que é quem conhece o lote
            text: protected.text,
            tags: protected.tags,
        });
    }

    prepared
}

/// Estimativa de tokens boa o bastante para um teto de segurança: ~4 caracteres por
/// token, mais uma folga fixa por item para a moldura JSON (`{"id":12,"text":""}`).
fn estimate_tokens(item: &BatchItem) -> usize {
    item.text.chars().count() / 4 + 10
}

/// Agrupa as falas sequencialmente, respeitando o teto de itens e o teto de tokens.
pub fn build_batches(items: &[BatchItem], max_items: usize, max_tokens: usize) -> Vec<Batch> {
    let max_items = max_items.max(1);
    let mut batches: Vec<Batch> = Vec::new();
    let mut current: Vec<BatchItem> = Vec::new();
    let mut tokens = 0usize;

    for item in items {
        let cost = estimate_tokens(item);
        let estouraria = !current.is_empty() && (current.len() >= max_items || tokens + cost > max_tokens);
        if estouraria {
            batches.push(Batch { index: batches.len(), items: std::mem::take(&mut current) });
            tokens = 0;
        }
        let mut item = item.clone();
        item.local_id = current.len() + 1;
        current.push(item);
        tokens += cost;
    }

    if !current.is_empty() {
        batches.push(Batch { index: batches.len(), items: current });
    }

    batches
}

/// Divide um lote em dois. Usada quando um lote falha repetidamente: pedaços menores
/// costumam passar onde o lote inteiro dava erro de tamanho ou de resposta truncada.
pub fn split(batch: &Batch) -> Option<(Batch, Batch)> {
    if batch.items.len() < 2 {
        return None;
    }
    let meio = batch.items.len() / 2;
    let renumerar = |fatia: &[BatchItem]| -> Vec<BatchItem> {
        fatia
            .iter()
            .enumerate()
            .map(|(i, item)| BatchItem { local_id: i + 1, ..item.clone() })
            .collect()
    };
    Some((
        Batch { index: batch.index, items: renumerar(&batch.items[..meio]) },
        Batch { index: batch.index, items: renumerar(&batch.items[meio..]) },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: usize, text: &str) -> BatchItem {
        BatchItem { event_id: id, local_id: 0, text: text.to_string(), tags: Vec::new() }
    }

    #[test]
    fn respeita_o_teto_de_itens() {
        let items: Vec<BatchItem> = (0..25).map(|i| item(i, "Uma fala curta.")).collect();
        let batches = build_batches(&items, 10, 100_000);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].items.len(), 10);
        assert_eq!(batches[2].items.len(), 5);
    }

    #[test]
    fn respeita_o_teto_de_tokens() {
        let longa = "a".repeat(400); // ~110 tokens estimados
        let items: Vec<BatchItem> = (0..10).map(|i| item(i, &longa)).collect();
        let batches = build_batches(&items, 100, 300);
        assert!(batches.len() > 1);
        assert!(batches.iter().all(|b| !b.items.is_empty()));
    }

    #[test]
    fn numeracao_local_recomeca_em_cada_lote() {
        let items: Vec<BatchItem> = (0..7).map(|i| item(i, "Fala.")).collect();
        let batches = build_batches(&items, 3, 100_000);
        for batch in &batches {
            let esperado: Vec<usize> = (1..=batch.items.len()).collect();
            let obtido: Vec<usize> = batch.items.iter().map(|i| i.local_id).collect();
            assert_eq!(obtido, esperado);
        }
    }

    #[test]
    fn nenhuma_fala_se_perde_no_agrupamento() {
        let items: Vec<BatchItem> = (0..53).map(|i| item(i, "Fala de teste.")).collect();
        let batches = build_batches(&items, 7, 100_000);
        let ids: Vec<usize> = batches.iter().flat_map(|b| b.items.iter().map(|i| i.event_id)).collect();
        assert_eq!(ids, (0..53).collect::<Vec<_>>());
    }

    #[test]
    fn item_unico_nao_divide() {
        let batch = Batch { index: 0, items: vec![item(1, "Só uma.")] };
        assert!(split(&batch).is_none());
    }

    #[test]
    fn divisao_renumera_os_dois_lados() {
        let items: Vec<BatchItem> = (0..4).map(|i| item(i, "Fala.")).collect();
        let batch = build_batches(&items, 10, 100_000).remove(0);
        let (a, b) = split(&batch).expect("lote de 4 itens divide");
        assert_eq!(a.items.iter().map(|i| i.local_id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(b.items.iter().map(|i| i.local_id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(b.items[0].event_id, 2);
    }
}
