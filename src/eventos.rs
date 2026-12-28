use crate::log;
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const UMA_HORA_MS: u64 = 3_600_000;
/// Um arquivo inválido mais novo que isso pode estar sendo gravado pelo hook: tenta de novo depois.
const TOLERANCIA_GRAVACAO_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reacao {
    Trabalhando,
    Esperando,
    Comemorar,
    Revisando,
    Acenar,
}

pub fn reacao_de(nome: &str) -> Option<Reacao> {
    match nome {
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "SubagentStart" => Some(Reacao::Trabalhando),
        "PermissionRequest" => Some(Reacao::Esperando),
        "Stop" => Some(Reacao::Comemorar),
        "PreCompact" | "PostCompact" => Some(Reacao::Revisando),
        "SessionStart" => Some(Reacao::Acenar),
        _ => None,
    }
}

#[derive(Deserialize)]
struct Evento {
    #[serde(rename = "eventName")]
    nome: String,
}

fn deve_logar_erro_pasta(kind: std::io::ErrorKind) -> bool {
    kind != std::io::ErrorKind::NotFound
}

/// Reads event files written by an external hook producer (`<ms>-<pid>-<hash>.json`).
pub struct LeitorEventos {
    pasta: PathBuf,
    ultimo_ms: u64,
    processados_no_ultimo_ms: HashSet<PathBuf>,
    avisou_pasta_ausente: bool,
}

impl LeitorEventos {
    /// Tudo que foi gravado antes de `agora_ms` é ignorado (não reproduz o histórico ao abrir).
    pub fn novo(pasta: PathBuf, agora_ms: u64) -> LeitorEventos {
        LeitorEventos {
            pasta,
            ultimo_ms: agora_ms,
            processados_no_ultimo_ms: HashSet::new(),
            avisou_pasta_ausente: false,
        }
    }

    pub fn ler(&mut self, agora_ms: u64) -> Vec<Reacao> {
        let mut novos = self.listar_novos(agora_ms);
        novos.sort();
        let mut reacoes = Vec::new();
        for (ms, caminho) in novos {
            match ler_evento(&caminho) {
                Ok(nome) => reacoes.extend(reacao_de(&nome)),
                Err(_) if ms.saturating_add(TOLERANCIA_GRAVACAO_MS) > agora_ms => break,
                Err(e) => log::registrar(&format!("evento ignorado {}: {e}", caminho.display())),
            }
            if ms > self.ultimo_ms {
                self.ultimo_ms = ms;
                self.processados_no_ultimo_ms.clear();
            }
            self.processados_no_ultimo_ms.insert(caminho);
        }
        reacoes
    }

    /// Arquivos com prefixo > `ultimo_ms` (ou no mesmo `ultimo_ms` ainda não processados); apaga os com mais de 1 h.
    fn listar_novos(&mut self, agora_ms: u64) -> Vec<(u64, PathBuf)> {
        let entradas = match std::fs::read_dir(&self.pasta) {
            Ok(e) => {
                self.avisou_pasta_ausente = false;
                e
            }
            Err(e) => {
                if deve_logar_erro_pasta(e.kind()) && !self.avisou_pasta_ausente {
                    log::registrar(&format!("pasta de eventos ilegível {}: {e}", self.pasta.display()));
                    self.avisou_pasta_ausente = true;
                }
                return Vec::new();
            }
        };
        let mut novos = Vec::new();
        for entrada in entradas.flatten() {
            let caminho = entrada.path();
            let Some(ms) = caminho.file_name().and_then(|n| n.to_str()).and_then(prefixo_ms) else { continue };
            if ms.saturating_add(UMA_HORA_MS) < agora_ms {
                if let Err(e) = std::fs::remove_file(&caminho) {
                    log::registrar(&format!("não apagou {}: {e}", caminho.display()));
                }
            } else if ms > self.ultimo_ms || (ms == self.ultimo_ms && !self.processados_no_ultimo_ms.contains(&caminho)) {
                novos.push((ms, caminho));
            }
        }
        novos
    }
}

fn prefixo_ms(nome: &str) -> Option<u64> {
    nome.split('-').next()?.parse().ok()
}

fn ler_evento(caminho: &Path) -> Result<String, String> {
    let texto = std::fs::read_to_string(caminho).map_err(|e| e.to_string())?;
    serde_json::from_str::<Evento>(&texto).map(|e| e.nome).map_err(|e| e.to_string())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;

    const INICIO: u64 = 1_790_000_000_000;

    fn gravar_arquivo(pasta: &Path, ms: u64, sufixo: &str, evento: &str) {
        let json = format!(r#"{{"version":1,"eventName":"{evento}","sessionId":"s","cwd":"c","occurredAt":{ms}}}"#);
        std::fs::write(pasta.join(format!("{ms}-{sufixo}.json")), json).unwrap();
    }

    fn gravar(pasta: &Path, ms: u64, evento: &str) {
        gravar_arquivo(pasta, ms, "1-abc", evento);
    }

    #[test]
    fn mapeia_eventos_conhecidos() {
        assert_eq!(reacao_de("PreToolUse"), Some(Reacao::Trabalhando));
        assert_eq!(reacao_de("PermissionRequest"), Some(Reacao::Esperando));
        assert_eq!(reacao_de("Stop"), Some(Reacao::Comemorar));
        assert_eq!(reacao_de("PreCompact"), Some(Reacao::Revisando));
        assert_eq!(reacao_de("SessionStart"), Some(Reacao::Acenar));
        assert_eq!(reacao_de("Qualquer"), None);
    }

    #[test]
    fn ignora_eventos_anteriores_ao_inicio() {
        let p = pasta_temp("ev-antes");
        gravar(&p, INICIO - 10, "Stop");
        let mut l = LeitorEventos::novo(p, INICIO);
        assert!(l.ler(INICIO + 500).is_empty());
    }

    #[test]
    fn devolve_novos_em_ordem_uma_vez_so() {
        let p = pasta_temp("ev-novos");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        gravar(&p, INICIO + 20, "Stop");
        gravar(&p, INICIO + 10, "PreToolUse");
        gravar(&p, INICIO + 15, "Desconhecido");
        assert_eq!(l.ler(INICIO + 5_000), vec![Reacao::Trabalhando, Reacao::Comemorar]);
        assert!(l.ler(INICIO + 5_500).is_empty());
    }

    #[test]
    fn apaga_eventos_com_mais_de_uma_hora() {
        let p = pasta_temp("ev-velhos");
        gravar(&p, INICIO - UMA_HORA_MS - 1, "Stop");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        l.ler(INICIO);
        assert_eq!(std::fs::read_dir(&p).unwrap().count(), 0);
    }

    #[test]
    fn arquivo_recente_invalido_e_relido() {
        let p = pasta_temp("ev-parcial");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        let nome = p.join(format!("{}-1-abc.json", INICIO + 10));
        std::fs::write(&nome, r#"{"eventName":"St"#).unwrap();
        assert!(l.ler(INICIO + 100).is_empty());
        gravar(&p, INICIO + 10, "Stop");
        assert_eq!(l.ler(INICIO + 600), vec![Reacao::Comemorar]);
    }

    #[test]
    fn arquivo_invalido_antigo_e_pulado() {
        let p = pasta_temp("ev-lixo");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        std::fs::write(p.join(format!("{}-1-abc.json", INICIO + 10)), "lixo").unwrap();
        gravar(&p, INICIO + 20, "Stop");
        assert_eq!(l.ler(INICIO + 10_000), vec![Reacao::Comemorar]);
    }

    #[test]
    fn dois_eventos_no_mesmo_ms_com_segundo_em_gravacao_nao_perdem_o_segundo() {
        let p = pasta_temp("ev-mesmo-ms");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        let ms = INICIO + 10;
        gravar_arquivo(&p, ms, "1-aaa", "PreToolUse");
        std::fs::write(p.join(format!("{ms}-2-bbb.json")), r#"{"eventName":"St"#).unwrap();

        // Primeiro ciclo lê o 1º e para no 2º (parcial dentro da tolerância).
        assert_eq!(l.ler(ms + 100), vec![Reacao::Trabalhando]);

        // Segundo ciclo: o 2º termina de gravar; só o 2º deve sair (o 1º não repete).
        gravar_arquivo(&p, ms, "2-bbb", "Stop");
        assert_eq!(l.ler(ms + 600), vec![Reacao::Comemorar]);
        assert!(l.ler(ms + 700).is_empty());
    }

    #[test]
    fn prefixo_u64_max_nao_da_overflow_com_saturating_add() {
        let p = pasta_temp("ev-max");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        std::fs::write(p.join(format!("{}-1-abc.json", u64::MAX)), r#"{"eventName":"bad"#).unwrap();
        assert!(l.ler(INICIO + 100).is_empty());
        gravar_arquivo(&p, u64::MAX, "1-abc", "Stop");
        assert_eq!(l.ler(INICIO + 200), vec![Reacao::Comemorar]);
    }

    #[test]
    fn pasta_ausente_devolve_vazio_e_segue() {
        let p = pasta_temp("ev-ausente").join("nao-existe");
        let mut l = LeitorEventos::novo(p.clone(), INICIO);
        assert!(l.ler(INICIO + 500).is_empty());
        assert!(l.ler(INICIO + 1_000).is_empty());
        std::fs::create_dir_all(&p).unwrap();
        gravar(&p, INICIO + 10, "Stop");
        assert_eq!(l.ler(INICIO + 5_000), vec![Reacao::Comemorar]);
    }

    #[test]
    fn nao_loga_quando_pasta_de_eventos_nao_existe() {
        assert!(!deve_logar_erro_pasta(std::io::ErrorKind::NotFound));
        assert!(deve_logar_erro_pasta(std::io::ErrorKind::PermissionDenied));
    }
}
