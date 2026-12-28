use crate::log;
use serde::{Deserialize, Serialize};
use std::path::Path;

const ESCALA_PADRAO: f32 = 0.5;
const ESCALA_MIN: f32 = 0.25;
const ESCALA_MAX: f32 = 1.0;
pub const ESCALA_P: f32 = 0.42;
pub const ESCALA_M: f32 = 0.5867;
pub const ESCALA_G: f32 = 0.80;
pub const ESCALA_MAX_HD: f32 = 1.0;
pub const MAX_PETS: usize = 5;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Config {
    #[serde(default)]
    pub pet: Option<String>,
    #[serde(default)]
    pub pets_ativos: Vec<String>,
    #[serde(default = "escala_padrao")]
    pub escala: f32,
    /// Verdadeiro = passeia só no canto direito (padrão, distrai menos).
    #[serde(default = "sim")]
    pub cantinho: bool,
    /// Onde o usuário soltou o pet na barra: centro da faixa de passeio do modo cantinho.
    #[serde(default)]
    pub ancora_x: Option<f32>,
    /// Pet solto fora da barra, parado nessa posição.
    #[serde(default)]
    pub solto: Option<(f32, f32)>,
    #[serde(default)]
    pub icone: Icone,
    /// Modo fantasma: cliques atravessam o pet.
    #[serde(default)]
    pub fantasma: bool,
    /// Minimizar a janela da galeria para a bandeja em vez de fechar.
    #[serde(default = "sim")]
    pub minimizar_para_bandeja: bool,
    /// Modo foco: reduz movimentos/comemorações espontâneas.
    #[serde(default)]
    pub modo_foco: bool,
    /// Quando ativo, o pet pode sentar na borda superior da janela em foco.
    #[serde(default)]
    pub sentar_janela_ativa: bool,
    /// Gravidade leve ao soltar o pet acima da barra de tarefas.
    #[serde(default = "sim")]
    pub gravidade: bool,
    /// Atalho global Ctrl+Alt+G para comemorar com todos os pets.
    #[serde(default = "sim")]
    pub atalho_comemorar: bool,
    /// Comemorações raras e espontâneas quando o pet está ocioso.
    #[serde(default = "sim")]
    pub comemoracao_aleatoria: bool,
}

/// Tray icon embedded in the executable (`res/icones.rc`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Icone {
    #[default]
    Padrao,
    Bot,
    Orb,
}

impl Icone {
    #[cfg(test)]
    pub fn recurso(self) -> u16 {
        match self {
            Icone::Padrao => 1,
            Icone::Bot => 2,
            Icone::Orb => 3,
        }
    }
}

fn escala_padrao() -> f32 {
    ESCALA_PADRAO
}

fn sim() -> bool {
    true
}

impl Default for Config {
    fn default() -> Config {
        Config {
            pet: None,
            pets_ativos: Vec::new(),
            escala: ESCALA_PADRAO,
            cantinho: true,
            ancora_x: None,
            solto: None,
            icone: Icone::Padrao,
            fantasma: false,
            minimizar_para_bandeja: true,
            modo_foco: false,
            sentar_janela_ativa: false,
            gravidade: true,
            atalho_comemorar: true,
            comemoracao_aleatoria: true,
        }
    }
}

impl Config {
    /// Pets ativos válidos (filtrados contra `disponiveis`, até `MAX_PETS`). Se vazio, migra de `pet`/primeiro disponível.
    pub fn ativos(&self, disponiveis: &[String]) -> Vec<String> {
        let validos: Vec<String> = self
            .pets_ativos
            .iter()
            .filter(|id| disponiveis.contains(id))
            .take(MAX_PETS)
            .cloned()
            .collect();
        if !validos.is_empty() {
            return validos;
        }
        escolher_pet(self, disponiveis).into_iter().collect()
    }

    /// Nível de tamanho mais próximo: 0 = P (<= 0.49), 1 = M (<= 0.70), 2 = G (<= 0.90), 3 = XG (100%).
    #[cfg(test)]
    pub fn nivel_escala(&self) -> u8 {
        if self.escala <= 0.49 {
            0
        } else if self.escala <= 0.70 {
            1
        } else if self.escala <= 0.90 {
            2
        } else {
            3
        }
    }
}

pub fn ler(caminho: &Path) -> Config {
    let texto = match std::fs::read_to_string(caminho) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Config::default(),
        Err(e) => {
            log::registrar(&format!("config ilegível, usando padrão: {e}"));
            return Config::default();
        }
    };
    let sem_bom = texto.trim_start_matches('\u{feff}');
    match serde_json::from_str::<Config>(sem_bom) {
        Ok(mut c) => {
            c.escala = if c.escala.is_finite() { c.escala.clamp(ESCALA_MIN, ESCALA_MAX) } else { ESCALA_PADRAO };
            c
        }
        Err(e) => {
            let backup = caminho.with_file_name("config.corrompido.bak");
            if let Err(err_bak) = std::fs::copy(caminho, &backup) {
                log::registrar(&format!("backup da config corrompida falhou: {err_bak}"));
            }
            log::registrar(&format!("config inválida, usando padrão: {e}"));
            Config::default()
        }
    }
}

/// Grava num `config.tmp.<pid>` com `sync_all()` e renomeia atomicamente (limpando temporário em erro).
pub fn salvar(caminho: &Path, cfg: &Config) -> Result<(), String> {
    if let Some(pasta) = caminho.parent() {
        std::fs::create_dir_all(pasta).map_err(|e| format!("criar {}: {e}", pasta.display()))?;
    }
    let texto = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = caminho.with_file_name(format!("config.tmp.{}", std::process::id()));
    let gravou = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut arq = std::fs::File::create(&tmp)?;
        arq.write_all(texto.as_bytes())?;
        arq.sync_all()?;
        Ok(())
    })();
    if let Err(e) = gravou {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("gravar {}: {e}", tmp.display()));
    }
    let mut ultimo_erro = None;
    for tentativa in 0..4u64 {
        match std::fs::rename(&tmp, caminho) {
            Ok(()) => return Ok(()),
            Err(e) => {
                ultimo_erro = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(10 * (tentativa + 1)));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!(
        "renomear para {}: {}",
        caminho.display(),
        ultimo_erro.expect("ao menos uma tentativa")
    ))
}

pub fn listar_pets(pasta: &Path) -> Vec<String> {
    let Ok(entradas) = std::fs::read_dir(pasta) else {
        log::registrar(&format!("pasta de pets ilegível: {}", pasta.display()));
        return Vec::new();
    };
    let mut pets: Vec<String> = entradas
        .flatten()
        .filter(|e| e.path().join("pet.json").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    pets.sort();
    pets
}

pub fn escolher_pet(cfg: &Config, pets: &[String]) -> Option<String> {
    cfg.pet.clone().filter(|p| pets.contains(p)).or_else(|| pets.first().cloned())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;

    #[test]
    fn arquivo_ausente_usa_padrao() {
        assert_eq!(ler(&pasta_temp("cfg-ausente").join("config.json")), Config::default());
    }

    #[test]
    fn json_invalido_usa_padrao() {
        let p = pasta_temp("cfg-invalido").join("config.json");
        std::fs::write(&p, "{ pet: ").unwrap();
        assert_eq!(ler(&p), Config::default());
    }

    #[test]
    fn escala_fora_da_faixa_e_limitada() {
        let p = pasta_temp("cfg-escala").join("config.json");
        std::fs::write(&p, r#"{"escala": 50}"#).unwrap();
        assert_eq!(ler(&p).escala, ESCALA_MAX);
    }

    #[test]
    fn salvar_e_ler_de_volta() {
        let p = pasta_temp("cfg-ida-volta").join("sub").join("config.json");
        let c = Config {
            pet: Some("demo-bot".into()),
            pets_ativos: vec!["demo-bot".into(), "demo-orb".into()],
            escala: 0.75,
            cantinho: false,
            ancora_x: Some(800.0),
            solto: Some((10.0, 20.0)),
            icone: Icone::Orb,
            fantasma: true,
            minimizar_para_bandeja: false,
            modo_foco: true,
            sentar_janela_ativa: true,
            gravidade: false,
            atalho_comemorar: false,
            comemoracao_aleatoria: false,
        };
        salvar(&p, &c).unwrap();
        assert_eq!(ler(&p), c);
    }

    #[test]
    fn config_antiga_sem_campos_novos_mantem_padroes() {
        let p = pasta_temp("cfg-legado").join("config.json");
        std::fs::write(&p, r#"{"pet": "demo-bot", "escala": 0.5, "cantinho": true}"#).unwrap();
        let c = ler(&p);
        assert_eq!(c.pet.as_deref(), Some("demo-bot"));
        assert!(c.pets_ativos.is_empty());
        assert!(!c.fantasma);
        assert!(c.minimizar_para_bandeja);
        assert!(!c.modo_foco);
        assert!(!c.sentar_janela_ativa);
        assert!(c.gravidade);
        assert!(c.atalho_comemorar);
        assert!(c.comemoracao_aleatoria);
        assert_eq!(c.icone, Icone::Padrao);
    }

    #[test]
    fn nivel_escala_classifica_p_m_g_e_xg() {
        assert_eq!(Config { escala: ESCALA_P, ..Config::default() }.nivel_escala(), 0);
        assert_eq!(Config { escala: 0.49, ..Config::default() }.nivel_escala(), 0);
        assert_eq!(Config { escala: ESCALA_M, ..Config::default() }.nivel_escala(), 1);
        assert_eq!(Config { escala: 0.70, ..Config::default() }.nivel_escala(), 1);
        assert_eq!(Config { escala: ESCALA_G, ..Config::default() }.nivel_escala(), 2);
        assert_eq!(Config { escala: 0.90, ..Config::default() }.nivel_escala(), 2);
        assert_eq!(Config { escala: ESCALA_MAX_HD, ..Config::default() }.nivel_escala(), 3);
    }

    #[test]
    fn ativos_migra_de_pet_unico_quando_lista_vazia() {
        let disp: Vec<String> = ["alfa", "zeta"].iter().map(|s| s.to_string()).collect();
        let c = Config { pet: Some("zeta".into()), ..Config::default() };
        assert_eq!(c.ativos(&disp), vec!["zeta"]);
        let c_sumiu = Config { pet: Some("sumiu".into()), ..Config::default() };
        assert_eq!(c_sumiu.ativos(&disp), vec!["alfa"]);
        assert!(c.ativos(&[]).is_empty());
    }

    #[test]
    fn ativos_filtra_indisponiveis_e_limita_a_max_pets() {
        let disp: Vec<String> = ["p1", "p2", "p3", "p4", "p5", "p6"].iter().map(|s| s.to_string()).collect();
        let c = Config {
            pet: Some("p6".into()),
            pets_ativos: ["sumiu", "p1", "p2", "invalido", "p3", "p4", "p5", "p6"].iter().map(|s| s.to_string()).collect(),
            ..Config::default()
        };
        assert_eq!(c.ativos(&disp), vec!["p1", "p2", "p3", "p4", "p5"]);
        let c_todos_sumiram = Config {
            pet: Some("p6".into()),
            pets_ativos: vec!["nao-existe".into()],
            ..Config::default()
        };
        assert_eq!(c_todos_sumiram.ativos(&disp), vec!["p6"]);
    }

    #[test]
    fn config_antiga_sem_icone_usa_padrao_e_aceita_legados() {
        let p = pasta_temp("cfg-icone").join("config.json");
        std::fs::write(&p, r#"{"pet": "demo-bot"}"#).unwrap();
        assert_eq!(ler(&p).icone, Icone::Padrao);
        assert_eq!(Icone::Padrao.recurso(), 1);
        std::fs::write(&p, r#"{"icone": "padrao"}"#).unwrap();
        assert_eq!(ler(&p).icone, Icone::Padrao);
        std::fs::write(&p, r#"{"icone": "bot"}"#).unwrap();
        assert_eq!(ler(&p).icone, Icone::Bot);
        std::fs::write(&p, r#"{"icone": "orb"}"#).unwrap();
        assert_eq!(ler(&p).icone, Icone::Orb);
    }

    #[test]
    fn lista_so_pastas_com_pet_json_em_ordem() {
        let p = pasta_temp("cfg-lista");
        for nome in ["zeta", "alfa"] {
            std::fs::create_dir(p.join(nome)).unwrap();
            std::fs::write(p.join(nome).join("pet.json"), "{}").unwrap();
        }
        std::fs::create_dir(p.join("vazia")).unwrap();
        std::fs::write(p.join("solto.txt"), "x").unwrap();
        assert_eq!(listar_pets(&p), vec!["alfa", "zeta"]);
    }

    #[test]
    fn escolhe_o_configurado_ou_o_primeiro() {
        let pets = vec!["alfa".to_string(), "zeta".to_string()];
        let mut c = Config { pet: Some("zeta".into()), ..Config::default() };
        assert_eq!(escolher_pet(&c, &pets).as_deref(), Some("zeta"));
        c.pet = Some("sumiu".into());
        assert_eq!(escolher_pet(&c, &pets).as_deref(), Some("alfa"));
        assert_eq!(escolher_pet(&c, &[]), None);
    }

    #[test]
    fn ler_remove_bom_utf8() {
        let p = pasta_temp("cfg-bom").join("config.json");
        std::fs::write(&p, "\u{feff}{\"pet\":\"demo-bot\",\"escala\":0.75}").unwrap();
        let c = ler(&p);
        assert_eq!(c.pet.as_deref(), Some("demo-bot"));
        assert_eq!(c.escala, 0.75);
    }

    #[test]
    fn json_invalido_faz_backup_corrompido_e_salvar_limpa_tmp() {
        let dir = pasta_temp("cfg-bak");
        let p = dir.join("config.json");
        std::fs::write(&p, "{ quebrado ").unwrap();
        assert_eq!(ler(&p), Config::default());
        assert_eq!(std::fs::read_to_string(dir.join("config.corrompido.bak")).unwrap(), "{ quebrado ");

        let c = Config { pet: Some("demo-orb".into()), ..Config::default() };
        salvar(&p, &c).unwrap();
        assert_eq!(ler(&p).pet.as_deref(), Some("demo-orb"));
        assert!(!dir.join(format!("config.tmp.{}", std::process::id())).exists());
    }
}
