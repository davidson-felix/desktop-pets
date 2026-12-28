//! Importação segura de pacotes de pets (`.zip` ou pasta) em Rust puro usando `flate2` e `crc32fast`.
use crate::validar;
use crc32fast::Hasher;
use flate2::read::DeflateDecoder;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_ENTRADAS: usize = 64;
const MAX_BYTES_DESCOMPRIMIDOS: usize = 64 * 1024 * 1024;
const ASSINATURA_EOCD: u32 = 0x0605_4b50;
const ASSINATURA_CD: u32 = 0x0201_4b50;
const ASSINATURA_LOCAL: u32 = 0x0403_4b50;

static SEQ_TEMP: AtomicU64 = AtomicU64::new(0);

struct PastaTempGuard(PathBuf);

fn criar_subpasta_unica(base: &Path, prefixo: &str) -> Result<PathBuf, String> {
    for _ in 0..8 {
        let seq = SEQ_TEMP.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = base.join(format!("{prefixo}-{}-{nanos}-{seq}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("criar pasta temporária: {e}")),
        }
    }
    Err("não foi possível alocar pasta temporária exclusiva".into())
}

impl PastaTempGuard {
    fn criar(prefixo: &str) -> Result<Self, String> {
        let dir = criar_subpasta_unica(&std::env::temp_dir(), &format!("desktop-pets-{prefixo}"))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PastaTempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ler_u16(buf: &[u8], off: usize) -> Result<u16, String> {
    let s = buf.get(off..off + 2).ok_or("arquivo zip truncado")?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn ler_u32(buf: &[u8], off: usize) -> Result<u32, String> {
    let s = buf.get(off..off + 4).ok_or("arquivo zip truncado")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn encontrar_eocd(dados: &[u8]) -> Result<usize, String> {
    if dados.len() < 22 {
        return Err("arquivo zip inválido ou truncado".into());
    }
    let inicio = dados.len().saturating_sub(22 + 65_535);
    for pos in (inicio..=dados.len() - 22).rev() {
        if ler_u32(dados, pos)? == ASSINATURA_EOCD {
            let tam_coment = ler_u16(dados, pos + 20)? as usize;
            if pos + 22 + tam_coment == dados.len() {
                return Ok(pos);
            }
        }
    }
    Err("cabeçalho EOCD do zip não encontrado".into())
}

/// Valida contra Zip-Slip (`..`, absoluto, `:`, NUL, controle, espaço/ponto final, DOS reservado) e normaliza para `/`.
fn validar_nome_entrada(bruto: &str) -> Result<String, String> {
    if bruto.is_empty() {
        return Err("entrada vazia no zip".into());
    }
    if bruto.contains('\0') || bruto.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("caminho inválido no zip (controle/NUL)".into());
    }
    if bruto.starts_with('/') || bruto.starts_with('\\') {
        return Err(format!("caminho absoluto recusado no zip: {bruto}"));
    }
    if bruto.contains(':') {
        return Err(format!("letra de unidade ou ADS recusado no zip: {bruto}"));
    }
    let normalizado = bruto.replace('\\', "/");
    let eh_dir = normalizado.ends_with('/');
    let sem_barra_final = normalizado.trim_end_matches('/');
    if sem_barra_final.is_empty() {
        return Err(format!("caminho inválido no zip: {bruto}"));
    }
    for parte in sem_barra_final.split('/') {
        if parte.is_empty() || parte == "." || parte == ".." {
            return Err(format!("travessia de pasta recusada no zip (Zip-Slip): {bruto}"));
        }
        if parte.ends_with(' ') || parte.ends_with('.') || crate::atlas::eh_nome_dos_reservado(parte) {
            return Err(format!("nome de entrada inválido/reservado no zip: {bruto}"));
        }
    }
    if eh_dir {
        Ok(format!("{sem_barra_final}/"))
    } else {
        Ok(sem_barra_final.to_string())
    }
}

fn arquivo_permitido_no_pacote(nome: &str) -> bool {
    if nome.eq_ignore_ascii_case("pet.json") {
        return true;
    }
    Path::new(nome)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("webp") || ext.eq_ignore_ascii_case("png"))
}

#[cfg(windows)]
fn eh_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn eh_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Lê um arquivo `.zip` inteiro em memória (Store=0 e Deflate=8), validando EOCD, Central Directory, CRC32,
/// limites de segurança (64 entradas, 64 MiB descomprimidos) e Zip-Slip.
pub fn ler_zip_em_memoria(caminho: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let meta = std::fs::metadata(caminho).map_err(|e| format!("ler metadados de {}: {e}", caminho.display()))?;
    if meta.len() > MAX_BYTES_DESCOMPRIMIDOS as u64 {
        return Err(format!("arquivo zip excede o limite de {} MiB", MAX_BYTES_DESCOMPRIMIDOS / (1024 * 1024)));
    }
    let dados = std::fs::read(caminho).map_err(|e| format!("ler {}: {e}", caminho.display()))?;
    let eocd = encontrar_eocd(&dados)?;

    let disco_atual = ler_u16(&dados, eocd + 4)?;
    let disco_cd = ler_u16(&dados, eocd + 6)?;
    let total_entradas = ler_u16(&dados, eocd + 10)?;
    let tam_cd = ler_u32(&dados, eocd + 12)?;
    let off_cd = ler_u32(&dados, eocd + 16)?;
    if disco_atual != 0 || disco_cd != 0 {
        return Err("zip dividido em múltiplos discos não é suportado".into());
    }
    if total_entradas == u16::MAX || tam_cd == u32::MAX || off_cd == u32::MAX {
        return Err("zip64 não é suportado".into());
    }
    let total_entradas = total_entradas as usize;
    if total_entradas > MAX_ENTRADAS {
        return Err(format!("zip excede o limite de {MAX_ENTRADAS} entradas ({total_entradas})"));
    }

    let cd_inicio = off_cd as usize;
    let cd_fim = cd_inicio.checked_add(tam_cd as usize).ok_or("offset do diretório central inválido")?;
    if cd_fim > eocd {
        return Err("diretório central do zip fora dos limites do arquivo".into());
    }

    let mut saida = Vec::with_capacity(total_entradas);
    let mut vistos = HashSet::new();
    let mut total_bytes: usize = 0;
    let mut pos = cd_inicio;

    for _ in 0..total_entradas {
        let cab_cd_fim = pos.checked_add(46).ok_or("offset do diretório central inválido")?;
        if cab_cd_fim > cd_fim || ler_u32(&dados, pos)? != ASSINATURA_CD {
            return Err("entrada corrompida no diretório central do zip".into());
        }
        let versao_criador = ler_u16(&dados, pos + 4)?;
        let flags = ler_u16(&dados, pos + 8)?;
        if (flags & 0x0001) != 0 {
            return Err("zip criptografado não é suportado".into());
        }
        let metodo = ler_u16(&dados, pos + 10)?;
        let crc_esperado = ler_u32(&dados, pos + 16)?;
        let tam_comp = ler_u32(&dados, pos + 20)? as usize;
        let tam_descomp = ler_u32(&dados, pos + 24)? as usize;
        let tam_nome = ler_u16(&dados, pos + 28)? as usize;
        let tam_extra = ler_u16(&dados, pos + 30)? as usize;
        let tam_coment = ler_u16(&dados, pos + 32)? as usize;
        let attr_ext = ler_u32(&dados, pos + 38)?;
        let off_local = ler_u32(&dados, pos + 42)? as usize;

        if tam_comp == u32::MAX as usize || tam_descomp == u32::MAX as usize || off_local == u32::MAX as usize {
            return Err("entrada zip64 não é suportada".into());
        }
        let fim_nome = cab_cd_fim.checked_add(tam_nome).ok_or("offset do diretório central inválido")?;
        let prox = fim_nome
            .checked_add(tam_extra)
            .and_then(|p| p.checked_add(tam_coment))
            .ok_or("offset do diretório central inválido")?;
        if prox > cd_fim {
            return Err("entrada do diretório central truncada".into());
        }
        let nome_bruto = std::str::from_utf8(&dados[cab_cd_fim..fim_nome])
            .map_err(|_| "nome de arquivo no zip não é UTF-8 válido".to_string())?;
        let nome = validar_nome_entrada(nome_bruto)?;
        pos = prox;

        let host = versao_criador >> 8;
        let modo_unix = attr_ext >> 16;
        if (modo_unix & 0o170_000) == 0o120_000 {
            return Err(format!("link simbólico recusado no zip: {nome}"));
        }
        if matches!(host, 0 | 10 | 14) && (attr_ext & 0x0400) != 0 {
            return Err(format!("reparse point recusado no zip: {nome}"));
        }

        if nome.ends_with('/') {
            continue;
        }
        if !vistos.insert(nome.clone()) {
            return Err(format!("entrada duplicada no zip: {nome}"));
        }

        let restante_limite = MAX_BYTES_DESCOMPRIMIDOS
            .checked_sub(total_bytes)
            .ok_or("limite total de descompressão excedido")?;
        if tam_descomp > restante_limite {
            return Err(format!(
                "zip excede o limite de {} MiB descomprimidos",
                MAX_BYTES_DESCOMPRIMIDOS / (1024 * 1024)
            ));
        }

        let local_cab_fim = off_local.checked_add(30).ok_or("offset local inválido")?;
        if local_cab_fim > cd_inicio || ler_u32(&dados, off_local)? != ASSINATURA_LOCAL {
            return Err(format!("cabeçalho local inválido para {nome}"));
        }
        let local_nome = ler_u16(&dados, off_local + 26)? as usize;
        let local_extra = ler_u16(&dados, off_local + 28)? as usize;
        let dados_inicio = local_cab_fim
            .checked_add(local_nome)
            .and_then(|p| p.checked_add(local_extra))
            .ok_or("offset de dados do zip inválido")?;
        let dados_fim = dados_inicio.checked_add(tam_comp).ok_or("tamanho comprimido inválido")?;
        if dados_fim > cd_inicio {
            return Err(format!("dados comprimidos truncados para {nome}"));
        }
        let fatia = &dados[dados_inicio..dados_fim];

        let conteudo = match metodo {
            0 => {
                if tam_comp != tam_descomp {
                    return Err(format!("tamanho inconsistente em entrada Store: {nome}"));
                }
                fatia.to_vec()
            }
            8 => {
                let mut dec = DeflateDecoder::new(fatia).take((restante_limite + 1) as u64);
                let mut buf = Vec::with_capacity(tam_descomp.min(restante_limite));
                dec.read_to_end(&mut buf)
                    .map_err(|e| format!("falha ao descomprimir {nome}: {e}"))?;
                if buf.len() > restante_limite {
                    return Err(format!(
                        "zip excede o limite de {} MiB descomprimidos",
                        MAX_BYTES_DESCOMPRIMIDOS / (1024 * 1024)
                    ));
                }
                if buf.len() != tam_descomp {
                    return Err(format!("tamanho descomprimido divergente para {nome}"));
                }
                buf
            }
            outro => return Err(format!("método de compressão {outro} não suportado em {nome}")),
        };

        let mut hasher = Hasher::new();
        hasher.update(&conteudo);
        if hasher.finalize() != crc_esperado {
            return Err(format!("CRC32 inválido para {nome}"));
        }

        total_bytes = total_bytes
            .checked_add(conteudo.len())
            .ok_or("limite total de descompressão excedido")?;
        saida.push((nome, conteudo));
    }

    Ok(saida)
}

/// Descompacta `origem` (`.zip`) em `staging`, aceitando `pet.json` na raiz ou numa única subpasta de topo.
/// Devolve o nome da subpasta de topo (se houver), para usar como id de reserva.
pub(crate) fn preparar_staging_zip(origem: &Path, staging: &Path) -> Result<Option<String>, String> {
    let entradas = ler_zip_em_memoria(origem)?;
    let uteis: Vec<(String, Vec<u8>)> = entradas
        .into_iter()
        .filter(|(nome, _)| !nome.starts_with("__MACOSX/"))
        .collect();
    if uteis.is_empty() {
        return Err("zip vazio".into());
    }

    let tem_raiz = uteis.iter().any(|(n, _)| n == "pet.json");
    let prefixo: Option<String> = if tem_raiz {
        None
    } else {
        let mut topos = HashSet::new();
        for (n, _) in &uteis {
            let Some((topo, _)) = n.split_once('/') else {
                return Err("zip não contém pet.json na raiz nem em pasta única".into());
            };
            topos.insert(topo.to_string());
        }
        if topos.len() != 1 {
            return Err("zip precisa ter pet.json na raiz ou dentro de uma única pasta".into());
        }
        topos.into_iter().next()
    };

    for (nome, dados) in uteis {
        let relativo = match &prefixo {
            Some(p) => nome
                .strip_prefix(&format!("{p}/"))
                .ok_or_else(|| format!("entrada inesperada fora da pasta do pet: {nome}"))?,
            None => nome.as_str(),
        };
        if relativo.contains('/') {
            return Err(format!("subpasta inesperada dentro do pacote do pet: {relativo}"));
        }
        if !arquivo_permitido_no_pacote(relativo) {
            return Err(format!("arquivo não permitido no pacote do pet: {relativo}"));
        }
        let destino = crate::atlas::arquivo_na_pasta(staging, relativo)
            .ok_or_else(|| format!("nome de arquivo inválido no pacote: {relativo}"))?;
        std::fs::write(&destino, &dados).map_err(|e| format!("gravar {relativo}: {e}"))?;
    }
    Ok(prefixo)
}

fn copiar_pasta_plana(origem: &Path, destino: &Path) -> Result<(), String> {
    let entradas = std::fs::read_dir(origem).map_err(|e| format!("ler pasta {}: {e}", origem.display()))?;
    let mut n_arqs = 0usize;
    let mut total_bytes = 0usize;
    for entrada in entradas {
        let entrada = entrada.map_err(|e| format!("ler entrada: {e}"))?;
        let caminho = entrada.path();
        let meta = std::fs::symlink_metadata(&caminho)
            .map_err(|e| format!("metadados de {}: {e}", caminho.display()))?;
        if meta.file_type().is_symlink() || eh_reparse_point(&meta) {
            return Err(format!("link simbólico recusado na importação: {}", caminho.display()));
        }
        if meta.is_dir() {
            continue;
        }
        if !meta.is_file() {
            return Err(format!("entrada especial recusada na importação: {}", caminho.display()));
        }
        let nome_os = entrada.file_name();
        let nome_str = nome_os
            .to_str()
            .ok_or_else(|| format!("nome de arquivo inválido: {}", caminho.display()))?;
        if !arquivo_permitido_no_pacote(nome_str) {
            return Err(format!("arquivo não permitido no pacote do pet: {nome_str}"));
        }
        let destino_arq = crate::atlas::arquivo_na_pasta(destino, nome_str)
            .ok_or_else(|| format!("nome de arquivo inválido no pacote: {nome_str}"))?;
        n_arqs += 1;
        if n_arqs > MAX_ENTRADAS {
            return Err(format!("pasta excede o limite de {MAX_ENTRADAS} arquivos"));
        }
        total_bytes = total_bytes
            .checked_add(meta.len() as usize)
            .ok_or("tamanho total da pasta excedeu o limite")?;
        if total_bytes > MAX_BYTES_DESCOMPRIMIDOS {
            return Err(format!(
                "pasta excede o limite de {} MiB",
                MAX_BYTES_DESCOMPRIMIDOS / (1024 * 1024)
            ));
        }
        std::fs::copy(&caminho, destino_arq).map_err(|e| format!("copiar {}: {e}", caminho.display()))?;
    }
    Ok(())
}

fn sanitizar_id(bruto: &str) -> Result<String, String> {
    if bruto.contains(':')
        || bruto.ends_with('.')
        || bruto.ends_with(' ')
        || bruto.bytes().any(|b| b < 0x20 || b == 0x7f)
        || crate::atlas::eh_nome_dos_reservado(bruto.trim())
    {
        return Err(format!("id de pet inválido: '{bruto}'"));
    }
    let mut limpo = String::with_capacity(bruto.len());
    for ch in bruto.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-' {
            limpo.push(ch);
        } else if ch.is_ascii_whitespace() {
            limpo.push('-');
        }
    }
    let limpo = limpo.trim_matches(|c| c == '-' || c == '_').to_string();
    if limpo.is_empty() || limpo == "." || limpo == ".." || crate::atlas::eh_nome_dos_reservado(&limpo) {
        return Err(format!("id de pet inválido: '{bruto}'"));
    }
    Ok(limpo)
}

fn extrair_id_pet(staging: &Path, reserva: Option<&str>) -> Result<String, String> {
    let texto = std::fs::read_to_string(staging.join("pet.json"))
        .map_err(|e| format!("pet.json ilegível após staging: {e}"))?;
    let sem_bom = texto.trim_start_matches('\u{feff}');
    let json: serde_json::Value = serde_json::from_str(sem_bom)
        .map_err(|e| format!("pet.json inválido após staging: {e}"))?;
    let bruto = json
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or(reserva)
        .ok_or("pet.json sem 'id' e sem nome de pasta utilizável")?;
    sanitizar_id(bruto)
}

fn instalar_atomico(staging: &Path, destino_pets: &Path, id: &str) -> Result<(), String> {
    std::fs::create_dir_all(destino_pets)
        .map_err(|e| format!("criar pasta de pets {}: {e}", destino_pets.display()))?;
    let tmp_dest = criar_subpasta_unica(destino_pets, &format!(".tmp-import-{id}"))?;
    if let Err(e) = copiar_pasta_plana(staging, &tmp_dest) {
        let _ = std::fs::remove_dir_all(&tmp_dest);
        return Err(e);
    }

    let final_dest = destino_pets.join(id);
    if final_dest.exists() {
        let backup = match criar_subpasta_unica(destino_pets, &format!(".bak-import-{id}")) {
            Ok(b) => {
                let _ = std::fs::remove_dir(&b);
                b
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp_dest);
                return Err(e);
            }
        };
        if let Err(e) = std::fs::rename(&final_dest, &backup) {
            let _ = std::fs::remove_dir_all(&tmp_dest);
            return Err(format!("preparar substituição de {id}: {e}"));
        }
        if let Err(e) = std::fs::rename(&tmp_dest, &final_dest) {
            let _ = std::fs::rename(&backup, &final_dest);
            let _ = std::fs::remove_dir_all(&tmp_dest);
            return Err(format!("instalar {id}: {e}"));
        }
        let _ = std::fs::remove_dir_all(&backup);
    } else if let Err(e) = std::fs::rename(&tmp_dest, &final_dest) {
        let _ = std::fs::remove_dir_all(&tmp_dest);
        return Err(format!("instalar {id}: {e}"));
    }
    Ok(())
}

/// Importa um pacote de pet (`.zip` ou pasta) para `destino_pets/<id>`, validando antes e instalando atomicamente.
pub fn importar_caminho(origem: &Path, destino_pets: &Path) -> Result<String, String> {
    let staging = PastaTempGuard::criar("import")?;
    let reserva: Option<String> = if origem.is_file() {
        let subpasta = preparar_staging_zip(origem, staging.path())?;
        subpasta.or_else(|| origem.file_stem().and_then(|s| s.to_str()).map(String::from))
    } else if origem.is_dir() {
        copiar_pasta_plana(origem, staging.path())?;
        origem.file_name().and_then(|s| s.to_str()).map(String::from)
    } else {
        return Err(format!("caminho não encontrado: {}", origem.display()));
    };

    let rel = validar::validar_pasta(staging.path());
    if !rel.valido {
        return Err(format!("pacote inválido: {}", rel.erros.join("; ")));
    }
    let id = extrair_id_pet(staging.path(), reserva.as_deref())?;
    instalar_atomico(staging.path(), destino_pets, &id)?;
    Ok(id)
}

#[cfg(test)]
pub(crate) mod testes_aux {
    use crc32fast::Hasher;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;
    use image::{Rgba, RgbaImage};
    use std::io::Write;

    /// Monta um arquivo `.zip` válido em memória (Store ou Deflate) para testes.
    pub fn criar_zip(entradas: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(nome, dados, comprimir) in entradas {
            let mut h = Hasher::new();
            h.update(dados);
            let crc = h.finalize();
            let (metodo, comp): (u16, Vec<u8>) = if comprimir {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(dados).unwrap();
                (8, enc.finish().unwrap())
            } else {
                (0, dados.to_vec())
            };
            let off_local = out.len() as u32;
            let nome_b = nome.as_bytes();
            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&metodo.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            out.extend_from_slice(&(dados.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nome_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nome_b);
            out.extend_from_slice(&comp);

            // Central directory header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&metodo.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(dados.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nome_b.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&off_local.to_le_bytes());
            cd.extend_from_slice(nome_b);
        }
        let off_cd = out.len() as u32;
        let tam_cd = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entradas.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entradas.len() as u16).to_le_bytes());
        out.extend_from_slice(&tam_cd.to_le_bytes());
        out.extend_from_slice(&off_cd.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    /// Gera um spritesheet válido (v1=9 linhas ou v2=11 linhas) com fundo transparente e pés alinhados em y=202.
    pub fn folha_valida(linhas: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(1536, linhas * 208, Rgba([0, 0, 0, 0]));
        let usadas = [6u32, 8, 8, 4, 5, 8, 6, 6, 6, 8, 8, 8];
        for lin in 0..linhas {
            let n = usadas[lin as usize];
            for col in 0..n {
                let x0 = col * 192 + 80;
                let y0 = lin * 208 + 160;
                // Muda levemente a cor por célula para linhas 9-10 terem poses distintas.
                let r = ((lin * 20 + col * 15) % 250) as u8;
                let g = ((col * 30 + 40) % 250) as u8;
                for dy in 0..42 {
                    for dx in 0..32 {
                        img.put_pixel(x0 + dx, y0 + dy, Rgba([r, g, 200, 255]));
                    }
                }
            }
        }
        img
    }

    pub fn png_bytes(img: &RgbaImage) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut buf);
        img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
        buf
    }
}

#[cfg(test)]
mod testes {
    use super::testes_aux::{criar_zip, folha_valida, png_bytes};
    use super::*;
    use crate::teste_util::pasta_temp;

    #[test]
    fn importar_zip_plano_deflate_e_store() {
        let raiz = pasta_temp("imp-plano");
        let destino = raiz.join("pets");
        let zip_path = raiz.join("meu_pet.zip");
        let pet_json = br#"{"id":"Demo Bot","displayName":"Demo Bot 1","spritesheetPath":"sheet.png"}"#;
        let sheet = png_bytes(&folha_valida(9));
        let zip = criar_zip(&[("pet.json", pet_json, false), ("sheet.png", &sheet, true)]);
        std::fs::write(&zip_path, zip).unwrap();

        let id = importar_caminho(&zip_path, &destino).unwrap();
        assert_eq!(id, "demo-bot");
        assert!(destino.join("demo-bot").join("pet.json").is_file());
        assert!(destino.join("demo-bot").join("sheet.png").is_file());
    }

    #[test]
    fn importar_zip_com_subpasta_unica() {
        let raiz = pasta_temp("imp-subpasta");
        let destino = raiz.join("pets");
        let zip_path = raiz.join("pacote.zip");
        let pet_json = br#"{"id":"demo-orb","displayName":"Orb 1","spritesheetPath":"sheet.png"}"#;
        let sheet = png_bytes(&folha_valida(9));
        let zip = criar_zip(&[
            ("demo-orb/pet.json", pet_json, true),
            ("demo-orb/sheet.png", &sheet, true),
        ]);
        std::fs::write(&zip_path, zip).unwrap();

        let id = importar_caminho(&zip_path, &destino).unwrap();
        assert_eq!(id, "demo-orb");
        assert!(destino.join("demo-orb").join("pet.json").is_file());
    }

    #[test]
    fn importar_pasta_de_pet_instala_e_atualiza() {
        let raiz = pasta_temp("imp-pasta");
        let origem = raiz.join("origem-pet");
        let destino = raiz.join("pets");
        std::fs::create_dir_all(&origem).unwrap();
        folha_valida(9).save(origem.join("sheet.png")).unwrap();
        std::fs::write(
            origem.join("pet.json"),
            r#"{"id":"demo-cube","displayName":"Cube 2","spritesheetPath":"sheet.png"}"#,
        )
        .unwrap();

        let id = importar_caminho(&origem, &destino).unwrap();
        assert_eq!(id, "demo-cube");
        assert!(destino.join("demo-cube").join("sheet.png").is_file());
        // Second import replaces atomically without error.
        assert_eq!(importar_caminho(&origem, &destino).unwrap(), "demo-cube");
    }

    #[test]
    fn rejeita_zip_slip() {
        let raiz = pasta_temp("imp-zipslip");
        let zip_path = raiz.join("malicioso.zip");
        let zip = criar_zip(&[("../evil.txt", b"boom", false)]);
        std::fs::write(&zip_path, zip).unwrap();
        let err = ler_zip_em_memoria(&zip_path).unwrap_err();
        assert!(err.contains("Zip-Slip") || err.contains("travessia"), "{err}");
    }

    #[test]
    fn rejeita_arquivo_nao_zip_ou_crc_corrompido() {
        let raiz = pasta_temp("imp-corrupto");
        let lixo = raiz.join("nao_e_zip.zip");
        std::fs::write(&lixo, b"isto nao e um arquivo zip valido").unwrap();
        assert!(ler_zip_em_memoria(&lixo).is_err());

        let crc_ruim = raiz.join("crc_ruim.zip");
        let mut zip = criar_zip(&[("pet.json", b"{}", false)]);
        // Corrompe um byte do payload ("{}") preservando cabeçalhos.
        let idx = zip.windows(2).position(|w| w == b"{}").unwrap();
        zip[idx] = b'X';
        std::fs::write(&crc_ruim, zip).unwrap();
        let err = ler_zip_em_memoria(&crc_ruim).unwrap_err();
        assert!(err.contains("CRC32"), "{err}");
    }

    #[test]
    fn rejeita_zip_bomb_acima_do_limite() {
        let raiz = pasta_temp("imp-bomb");
        let zip_path = raiz.join("bomba.zip");
        // 65 MiB de zeros comprimidos (cabe facilmente em <100 KiB no disco, mas excede 64 MiB).
        let payload = vec![0u8; 65 * 1024 * 1024];
        let zip = criar_zip(&[("sheet.png", &payload, true)]);
        std::fs::write(&zip_path, zip).unwrap();
        let err = ler_zip_em_memoria(&zip_path).unwrap_err();
        assert!(err.contains("64 MiB"), "{err}");
    }

    #[test]
    fn rejeita_nomes_reservados_dos_ads_e_espaco_ponto_final() {
        for ruim in ["CON", "con.json", "PRN.webp", "AUX", "NUL.png", "COM1", "lpt9.webp", "a:b", "pet.json ", "pet.json."] {
            assert!(validar_nome_entrada(ruim).is_err(), "deveria recusar entrada '{ruim}'");
        }
        for id_ruim in ["CON", "nul", "AUX", "com1", "lpt9", "pet:ads", "pet.", "pet "] {
            assert!(sanitizar_id(id_ruim).is_err(), "deveria recusar id '{id_ruim}'");
        }
    }

    #[test]
    fn rejeita_symlink_unix_em_zip() {
        let raiz = pasta_temp("imp-symlink-zip");
        let zip_path = raiz.join("symlink.zip");
        let mut zip = criar_zip(&[("sheet.png", b"link", false)]);
        // Localiza Central Directory (PK\x01\x02) e injeta version_made_by=Unix(3) + S_IFLNK (0o120777 << 16).
        let cd_pos = zip.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        zip[cd_pos + 4..cd_pos + 6].copy_from_slice(&((3u16 << 8) | 20).to_le_bytes());
        zip[cd_pos + 38..cd_pos + 42].copy_from_slice(&(0o120_777u32 << 16).to_le_bytes());
        std::fs::write(&zip_path, zip).unwrap();

        let err = ler_zip_em_memoria(&zip_path).unwrap_err();
        assert!(err.contains("simbólico"), "{err}");
    }

    #[test]
    fn rejeita_extensao_nao_permitida_no_zip_e_na_pasta() {
        let raiz = pasta_temp("imp-ext");
        let staging = raiz.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let zip_path = raiz.join("exe.zip");
        let zip = criar_zip(&[("pet.json", b"{}", false), ("evil.exe", b"MZ", false)]);
        std::fs::write(&zip_path, zip).unwrap();
        let err = preparar_staging_zip(&zip_path, &staging).unwrap_err();
        assert!(err.contains("não permitido"), "{err}");

        let pasta_origem = raiz.join("pasta-bat");
        let pasta_dest = raiz.join("dest");
        std::fs::create_dir_all(&pasta_origem).unwrap();
        std::fs::create_dir_all(&pasta_dest).unwrap();
        std::fs::write(pasta_origem.join("pet.json"), "{}").unwrap();
        std::fs::write(pasta_origem.join("run.bat"), "echo boom").unwrap();
        let err_pasta = copiar_pasta_plana(&pasta_origem, &pasta_dest).unwrap_err();
        assert!(err_pasta.contains("não permitido"), "{err_pasta}");
    }

    #[cfg(windows)]
    #[test]
    fn rejeita_reparse_point_em_copiar_pasta_plana() {
        let raiz = pasta_temp("imp-junction");
        let alvo = raiz.join("alvo-fora");
        let origem = raiz.join("origem");
        let dest = raiz.join("dest");
        std::fs::create_dir_all(&alvo).unwrap();
        std::fs::create_dir_all(&origem).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        let junction = origem.join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&alvo)
            .output()
            .unwrap();
        assert!(status.status.success(), "mklink /J falhou: {:?}", status);
        let err = copiar_pasta_plana(&origem, &dest).unwrap_err();
        assert!(err.contains("simbólico"), "{err}");
    }
}
