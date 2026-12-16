// src-tauri/src/archive.rs
// Legendas dentro de arquivos compactados.
//
// Site de legenda quase nunca entrega o `.srt` solto: vem num `.zip`, `.rar` ou `.7z`,
// às vezes com vários episódios ou várias versões de sincronia dentro. Este módulo abre
// o pacote, tira de lá só os arquivos de legenda e deixa o resto em paz.
//
// A extração vai para uma pasta do app, nunca para a pasta do usuário: o arquivo
// traduzido é que sai ao lado do compactado original, onde ele espera encontrá-lo.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{Result, SubLocError};
use crate::parser::EXTENSOES_LEGENDA;

/// Formatos de compactado aceitos.
pub const EXTENSOES: [&str; 3] = ["zip", "rar", "7z"];

/// Teto para o `.7z`. É o único formato que precisa ser extraído inteiro antes de dar
/// para saber o que tem dentro; sem um limite, alguém arrastando um pacote com o vídeo
/// junto encheria o disco sem aviso.
const MAX_7Z_BYTES: u64 = 200 * 1024 * 1024;

/// Pasta onde as legendas deste compactado são extraídas — uma por compactado, derivada
/// do caminho dele. Sendo determinística, uma retomada de progresso depois de fechar o app
/// continua encontrando o mesmo arquivo extraído.
pub fn extraction_dir(base: &Path, archive: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(archive.to_string_lossy().as_bytes()));
    base.join("extraidos").join(&digest[..8])
}

pub fn is_archive(path: &Path) -> bool {
    extensao(path).is_some_and(|e| EXTENSOES.contains(&e.as_str()))
}

fn extensao(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn e_legenda(nome: &str) -> bool {
    Path::new(nome)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| EXTENSOES_LEGENDA.contains(&e.as_str()))
}

/// Tira do compactado todas as legendas que houver dentro, gravando-as em `destino`.
///
/// Devolve os caminhos extraídos, em ordem alfabética — com várias legendas no pacote
/// (episódios diferentes, versões de sincronia), quem escolhe é o usuário.
pub fn extract_subtitles(archive: &Path, destino: &Path) -> Result<Vec<PathBuf>> {
    // Começa limpo: sobra de uma abertura anterior confundiria a lista mostrada na tela.
    if destino.exists() {
        let _ = fs::remove_dir_all(destino);
    }
    fs::create_dir_all(destino)?;

    let formato = extensao(archive).unwrap_or_default();
    let mut extraidos = match formato.as_str() {
        "zip" => extrair_zip(archive, destino)?,
        "rar" => extrair_rar(archive, destino)?,
        "7z" => extrair_7z(archive, destino)?,
        outro => return Err(SubLocError::UnsupportedFormat(format!(".{outro}"))),
    };

    extraidos.sort();
    Ok(extraidos)
}

/// Nome de destino livre de conflito: duas pastas dentro do pacote podem ter legendas de
/// mesmo nome, e uma não pode sobrescrever a outra.
fn destino_livre(destino: &Path, nome_interno: &str) -> PathBuf {
    let base = Path::new(nome_interno)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("legenda.srt");

    let caminho = destino.join(base);
    if !caminho.exists() {
        return caminho;
    }

    let stem = Path::new(base).file_stem().and_then(|s| s.to_str()).unwrap_or("legenda");
    let ext = Path::new(base).extension().and_then(|s| s.to_str()).unwrap_or("srt");
    for n in 2..1000 {
        let tentativa = destino.join(format!("{stem} ({n}).{ext}"));
        if !tentativa.exists() {
            return tentativa;
        }
    }
    caminho
}

fn extrair_zip(archive: &Path, destino: &Path) -> Result<Vec<PathBuf>> {
    let arquivo = fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(arquivo)
        .map_err(|e| SubLocError::Archive(format!("não consegui abrir o ZIP: {e}")))?;

    let mut extraidos = Vec::new();
    for i in 0..zip.len() {
        let mut entrada = zip
            .by_index(i)
            .map_err(|e| SubLocError::Archive(format!("entrada ilegível no ZIP: {e}")))?;

        if !entrada.is_file() || !e_legenda(entrada.name()) {
            continue;
        }

        let mut conteudo = Vec::new();
        entrada.read_to_end(&mut conteudo)?;

        let caminho = destino_livre(destino, entrada.name());
        fs::write(&caminho, conteudo)?;
        extraidos.push(caminho);
    }
    Ok(extraidos)
}

fn extrair_rar(archive: &Path, destino: &Path) -> Result<Vec<PathBuf>> {
    let mut cursor = unrar::Archive::new(archive)
        .open_for_processing()
        .map_err(|e| SubLocError::Archive(format!("não consegui abrir o RAR: {e}")))?;

    let mut extraidos = Vec::new();
    // O unrar é sequencial: a cada cabeçalho lido é preciso decidir entre extrair e
    // pular, e as duas ações devolvem o cursor já posicionado na entrada seguinte.
    while let Some(cabecalho) = cursor
        .read_header()
        .map_err(|e| SubLocError::Archive(format!("entrada ilegível no RAR: {e}")))?
    {
        let nome = cabecalho.entry().filename.to_string_lossy().to_string();

        cursor = if cabecalho.entry().is_file() && e_legenda(&nome) {
            let caminho = destino_livre(destino, &nome);
            let proximo = cabecalho
                .extract_to(&caminho)
                .map_err(|e| SubLocError::Archive(format!("falha ao extrair \"{nome}\": {e}")))?;
            extraidos.push(caminho);
            proximo
        } else {
            cabecalho
                .skip()
                .map_err(|e| SubLocError::Archive(format!("falha ao percorrer o RAR: {e}")))?
        };
    }
    Ok(extraidos)
}

fn extrair_7z(archive: &Path, destino: &Path) -> Result<Vec<PathBuf>> {
    let tamanho = fs::metadata(archive)?.len();
    if tamanho > MAX_7Z_BYTES {
        return Err(SubLocError::Archive(format!(
            "este .7z tem {} MB. Extraia a legenda dele manualmente e arraste o arquivo de legenda.",
            tamanho / (1024 * 1024)
        )));
    }

    // Diferente de ZIP e RAR, aqui não dá para extrair entrada por entrada sem descompactar
    // tudo, então o pacote inteiro sai para uma pasta temporária e só as legendas ficam.
    let bruto = destino.join("_7z");
    fs::create_dir_all(&bruto)?;
    sevenz_rust::decompress_file(archive, &bruto)
        .map_err(|e| SubLocError::Archive(format!("não consegui abrir o 7z: {e}")))?;

    let mut extraidos = Vec::new();
    recolher_legendas(&bruto, destino, &mut extraidos)?;
    let _ = fs::remove_dir_all(&bruto);
    Ok(extraidos)
}

/// Move para `destino` toda legenda encontrada em `origem`, incluindo subpastas.
fn recolher_legendas(origem: &Path, destino: &Path, achados: &mut Vec<PathBuf>) -> Result<()> {
    for entrada in fs::read_dir(origem)? {
        let caminho = entrada?.path();
        if caminho.is_dir() {
            recolher_legendas(&caminho, destino, achados)?;
            continue;
        }
        let Some(nome) = caminho.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !e_legenda(nome) {
            continue;
        }
        let alvo = destino_livre(destino, nome);
        fs::rename(&caminho, &alvo).or_else(|_| fs::copy(&caminho, &alvo).map(|_| ()))?;
        achados.push(alvo);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconhece_os_formatos_aceitos() {
        assert!(is_archive(Path::new("Pacote.zip")));
        assert!(is_archive(Path::new("Pacote.RAR")));
        assert!(is_archive(Path::new("Pacote.7z")));
        assert!(!is_archive(Path::new("legenda.srt")));
        assert!(!is_archive(Path::new("filme.mkv")));
    }

    #[test]
    fn reconhece_legenda_pelo_nome_interno() {
        assert!(e_legenda("Serie/S01E01.srt"));
        assert!(e_legenda("LEGENDA.ASS"));
        assert!(e_legenda("web.vtt"));
        assert!(!e_legenda("leia-me.txt"));
        assert!(!e_legenda("capa.jpg"));
    }

    #[test]
    fn nao_deixa_uma_legenda_sobrescrever_a_outra() {
        let destino = std::env::temp_dir().join("subloc-teste-colisao");
        let _ = fs::remove_dir_all(&destino);
        fs::create_dir_all(&destino).expect("pasta de teste");

        let primeiro = destino_livre(&destino, "pt/Filme.srt");
        assert_eq!(primeiro.file_name().unwrap(), "Filme.srt");
        fs::write(&primeiro, "a").expect("grava");

        let segundo = destino_livre(&destino, "en/Filme.srt");
        assert_eq!(segundo.file_name().unwrap(), "Filme (2).srt");
    }
}
