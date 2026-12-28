use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const TAMANHO_MAXIMO: u64 = 1_000_000;
const MAX_ARQUIVOS_BACKUP: usize = 2;

struct LogEstado {
    caminho: PathBuf,
    tamanho_atual: u64,
}

static ESTADO: OnceLock<Mutex<LogEstado>> = OnceLock::new();

/// Caminho rotacionado: `log.txt` -> `log.1.txt`, `log.2.txt`.
pub fn caminho_rotacionado(caminho: &Path, indice: usize) -> PathBuf {
    let stem = caminho.file_stem().and_then(|s| s.to_str()).unwrap_or("log");
    match caminho.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => caminho.with_file_name(format!("{stem}.{indice}.{ext}")),
        _ => caminho.with_file_name(format!("{stem}.{indice}")),
    }
}

/// Rotaciona `log.2.txt <- log.1.txt <- log.txt` (até 3 arquivos × `TAMANHO_MAXIMO`).
pub fn rotacionar_arquivos(caminho: &Path) -> std::io::Result<()> {
    let ultimo = caminho_rotacionado(caminho, MAX_ARQUIVOS_BACKUP);
    if ultimo.exists() {
        std::fs::remove_file(&ultimo)?;
    }
    for i in (1..MAX_ARQUIVOS_BACKUP).rev() {
        let orig = caminho_rotacionado(caminho, i);
        let dest = caminho_rotacionado(caminho, i + 1);
        if orig.exists() {
            std::fs::rename(&orig, &dest)?;
        }
    }
    if caminho.exists() {
        let primeiro = caminho_rotacionado(caminho, 1);
        std::fs::rename(caminho, &primeiro)?;
    }
    Ok(())
}

/// Define o arquivo de log. Se já passar de `TAMANHO_MAXIMO`, rotaciona antes de iniciar.
pub fn iniciar(caminho: PathBuf) {
    if let Some(pasta) = caminho.parent() {
        let _ = std::fs::create_dir_all(pasta);
    }
    let mut tamanho_atual = std::fs::metadata(&caminho).map(|m| m.len()).unwrap_or(0);
    if tamanho_atual > TAMANHO_MAXIMO && rotacionar_arquivos(&caminho).is_ok() {
        tamanho_atual = std::fs::metadata(&caminho).map(|m| m.len()).unwrap_or(0);
    }
    let _ = ESTADO.set(Mutex::new(LogEstado { caminho, tamanho_atual }));
}

fn formatar_timestamp_utc(segundos: u64) -> String {
    let dias = (segundos / 86_400) as i64;
    let resto = (segundos % 86_400) as u32;
    let hora = resto / 3_600;
    let min = (resto % 3_600) / 60;
    let seg = resto % 60;

    let z = dias + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = y + i64::from(m <= 2);

    format!("{ano:04}-{m:02}-{d:02}T{hora:02}:{min:02}:{seg:02}Z")
}

fn formatar_linha(agora: SystemTime, msg: &str) -> String {
    let segundos = agora.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let ts = formatar_timestamp_utc(segundos);
    format!("[{ts}] {msg}\n")
}

fn registrar_em(estado: &mut LogEstado, msg: &str, agora: SystemTime, limite: u64) {
    let linha = formatar_linha(agora, msg);
    let bytes = linha.as_bytes();
    if estado.tamanho_atual > 0 && estado.tamanho_atual.saturating_add(bytes.len() as u64) > limite {
        if rotacionar_arquivos(&estado.caminho).is_ok() {
            estado.tamanho_atual = 0;
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&estado.caminho) {
        if f.write_all(bytes).is_ok() {
            estado.tamanho_atual = estado.tamanho_atual.saturating_add(bytes.len() as u64);
        }
    }
}

/// Acrescenta uma linha com horário legível UTC. Falha ao gravar ou rotacionar não interrompe o processo.
pub fn registrar(msg: &str) {
    let Some(lock) = ESTADO.get() else { return };
    let Ok(mut estado) = lock.lock() else { return };
    registrar_em(&mut estado, msg, SystemTime::now(), TAMANHO_MAXIMO);
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;
    use std::time::Duration;

    #[test]
    fn formata_timestamp_legivel_utc() {
        assert_eq!(formatar_timestamp_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(formatar_timestamp_utc(1_700_000_000), "2023-11-14T22:13:20Z");
    }

    #[test]
    fn rotaciona_no_limite_e_desloca_ate_dois_backups() {
        let dir = pasta_temp("log-rotacao");
        let caminho = dir.join("log.txt");
        let p1 = caminho_rotacionado(&caminho, 1);
        let p2 = caminho_rotacionado(&caminho, 2);

        let mut estado = LogEstado { caminho: caminho.clone(), tamanho_atual: 0 };
        let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let limite = (formatar_linha(t0, "linha-1").len() * 2) as u64;
        registrar_em(&mut estado, "linha-1", t0, limite);
        registrar_em(&mut estado, "linha-2", t0, limite);
        assert!(caminho.exists());
        assert!(!p1.exists());

        // 3ª linha ultrapassa `limite` -> log.txt vira log.1.txt e novo log.txt começa limpo.
        registrar_em(&mut estado, "linha-3", t0, limite);
        assert!(p1.exists());
        assert!(!p2.exists());
        assert!(std::fs::read_to_string(&p1).unwrap().contains("linha-1"));
        assert!(std::fs::read_to_string(&caminho).unwrap().contains("linha-3"));

        // Segunda rotação -> log.1.txt vira log.2.txt.
        registrar_em(&mut estado, "linha-4", t0, limite);
        registrar_em(&mut estado, "linha-5", t0, limite);
        assert!(p2.exists());
        assert!(std::fs::read_to_string(&p2).unwrap().contains("linha-1"));
        assert!(std::fs::read_to_string(&p1).unwrap().contains("linha-3"));
        assert!(std::fs::read_to_string(&caminho).unwrap().contains("linha-5"));

        // Terceira rotação descarta o log.2.txt mais antigo sem criar log.3.txt.
        registrar_em(&mut estado, "linha-6", t0, limite);
        registrar_em(&mut estado, "linha-7", t0, limite);
        assert!(!caminho_rotacionado(&caminho, 3).exists());
        assert!(std::fs::read_to_string(&p2).unwrap().contains("linha-3"));
    }

    #[test]
    fn respeita_fronteira_exata_do_limite_antes_de_rotacionar() {
        let dir = pasta_temp("log-limite");
        let caminho = dir.join("log.txt");
        let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let linha = formatar_linha(t0, "exata");
        let limite = linha.len() as u64;

        let mut estado = LogEstado { caminho: caminho.clone(), tamanho_atual: 0 };
        registrar_em(&mut estado, "exata", t0, limite);
        assert_eq!(estado.tamanho_atual, limite);
        assert!(!caminho_rotacionado(&caminho, 1).exists());

        // 1 byte acima já rotaciona.
        registrar_em(&mut estado, "a", t0, limite);
        assert!(caminho_rotacionado(&caminho, 1).exists());
        assert!(std::fs::read_to_string(&caminho).unwrap().contains(" a\n"));
    }

    #[test]
    fn caminho_somente_leitura_ou_invalido_nao_entra_em_panico() {
        let dir = pasta_temp("log-readonly");
        let caminho = dir.join("log.txt");
        std::fs::write(&caminho, "anterior").unwrap();
        let mut perms = std::fs::metadata(&caminho).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&caminho, perms).unwrap();

        let mut estado = LogEstado { caminho: caminho.clone(), tamanho_atual: 8 };
        // Mesmo não conseguindo gravar no arquivo somente leitura, não deve dar panic.
        registrar_em(&mut estado, "bloqueada", UNIX_EPOCH, 4);

        // Restaura permissão para limpeza eventual.
        let mut perms = std::fs::metadata(&caminho).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = std::fs::set_permissions(&caminho, perms);

        // Caminho em diretório inexistente também não entra em pânico.
        let mut invalido = LogEstado {
            caminho: dir.join("nao-existe").join("sub").join("log.txt"),
            tamanho_atual: 0,
        };
        registrar_em(&mut invalido, "sem-pasta", UNIX_EPOCH, 100);
    }
}
