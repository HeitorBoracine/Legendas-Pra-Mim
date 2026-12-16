// src-tauri/src/util.rs
// Utilidades pequenas demais para merecerem um módulo próprio.

/// Data e hora atuais em ISO 8601 UTC.
pub fn agora_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Data de hoje no fuso do usuário, no formato `AAAA-MM-DD`.
///
/// Tem que ser o fuso dele, e não UTC: o registro de consumo diário zera na virada do
/// dia, e em Brasília o dia UTC vira às 21h — o contador do usuário zeraria no meio da
/// noite de trabalho dele.
pub fn hoje_local() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formato_iso_valido() {
        let carimbo = agora_iso();
        assert_eq!(carimbo.len(), 20);
        assert!(carimbo.ends_with('Z'));
        assert_eq!(carimbo.as_bytes()[10], b'T');
        let ano: i32 = carimbo[..4].parse().expect("ano numérico");
        assert!((2024..2100).contains(&ano));
    }

    #[test]
    fn data_local_tem_o_formato_do_registro_diario() {
        let hoje = hoje_local();
        assert_eq!(hoje.len(), 10);
        assert_eq!(hoje.matches('-').count(), 2);
    }
}
