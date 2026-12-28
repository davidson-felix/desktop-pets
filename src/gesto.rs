//! Procedural movement: per-entity behavior profiles and gesture math over time.
//! Declared in `pet.json` -> `"engine": {"perfil": {"estilo": "voar", "gestos": [...]}}`
//! (or `"behaviorProfile": {...}`); without the block, entities walk and cycle jump, spin, and stretch.
//! Custom action sheets (`"golpes"`, 4x4 pose grid) are also supported by name.
use crate::atlas::Anim;
use serde::Deserialize;
use std::f32::consts::{PI, TAU};
use std::path::Path;

const ALTURA_PULO_PX: f32 = 24.0;
const ALTURA_PULO_MIN_PX: f32 = 8.0;
const ALTURA_PULO_MAX_PX: f32 = 48.0;
const VELOCIDADE_PADRAO: f32 = 1.0;
const VELOCIDADE_MIN: f32 = 0.4;
const VELOCIDADE_MAX: f32 = 2.2;
const FREQUENCIA_GESTO_PADRAO: f32 = 1.0;
const FREQUENCIA_GESTO_MIN: f32 = 0.4;
const FREQUENCIA_GESTO_MAX: f32 = 2.5;
const ALTURA_VOO_PX: f32 = 36.0;
const BALANCO_VOO_PX: f32 = 4.0;
const BALANCO_VOO_HZ: f32 = 0.8;
/// Tempo e distância (px até o alvo) para decolar e pousar sem tranco.
const DECOLAGEM_S: f32 = 0.6;
const POUSO_PX: f32 = 40.0;
const ESTICADA: f32 = 0.08;
const PULSOS_AURA: f32 = 3.0;
/// Fração do teleporte em que o pet some (fumaça) e reaparece.
const SOME_ATE: f32 = 0.35;
const REAPARECE_DE: f32 = 0.65;
/// Poses in a custom action sprite sheet (4x4 grid).
pub const POSES_GOLPE: u8 = 16;
const QUADROS_GOLPE_MAX: usize = 600;
const FPS_GOLPE_PADRAO: f32 = 12.0;
const FPS_GOLPE: std::ops::RangeInclusive<f32> = 1.0..=30.0;
/// In clone actions, side copies appear starting at this fraction of the action duration.
const CLONES_DE: f32 = 0.35;
const CLONES_SURGEM_EM: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Estilo {
    Andar,
    Voar,
    Teleporte,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesto {
    Pular,
    Girar,
    Espreguicar,
    Aura,
    Leap,
    /// Só pelo estilo `teleporte`: some numa fumaça e reaparece no alvo.
    Teleporte,
    /// Golpe desenhado: `i` é a posição em `Perfil::golpes`; o resto é copiado de lá para o gesto ser `Copy`.
    Golpe { i: u8, quadros: u16, fps: u8, troca: bool, clones: bool },
}

/// Golpe da folha especial: a pose de cada quadro e o que acontece junto (troca de lugar, clones).
#[derive(Clone, Debug, PartialEq)]
pub struct Golpe {
    pub nome: String,
    pub poses: Vec<u8>,
    pub troca: bool,
    pub clones: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Perfil {
    pub estilo: Estilo,
    pub gestos: Vec<Gesto>,
    pub golpes: Vec<Golpe>,
    pub fps_golpes: f32,
    /// Arquivo da folha de golpes (na pasta do pet), quando houver golpes.
    pub folha_golpes: Option<String>,
    /// Golpe usado como quadro de deslocamento (o de nome igual ao estilo).
    pub desloca: Option<u8>,
    pub velocidade: f32,
    pub altura_pulo: f32,
    pub frequencia_gesto: f32,
    pub fala: Option<String>,
}

impl Default for Perfil {
    fn default() -> Perfil {
        Perfil {
            estilo: Estilo::Andar,
            gestos: vec![Gesto::Pular, Gesto::Girar, Gesto::Espreguicar],
            golpes: Vec::new(),
            fps_golpes: FPS_GOLPE_PADRAO,
            folha_golpes: None,
            desloca: None,
            velocidade: VELOCIDADE_PADRAO,
            altura_pulo: ALTURA_PULO_PX,
            frequencia_gesto: FREQUENCIA_GESTO_PADRAO,
            fala: None,
        }
    }
}

impl Perfil {
    /// Pose (0..16) do golpe `i` no instante `t`; `repetir` = em laço (deslocamento), senão segura a última.
    pub fn pose_golpe(&self, i: u8, t: f32, repetir: bool) -> usize {
        let Some(g) = self.golpes.get(i as usize) else { return 0 };
        if g.poses.is_empty() {
            return 0;
        }
        let n = (t.max(0.0) * self.fps_golpes) as usize;
        let k = if repetir { n % g.poses.len() } else { n.min(g.poses.len() - 1) };
        g.poses[k] as usize
    }

    /// O mesmo perfil sem os golpes (a folha falhou ao carregar).
    pub fn sem_golpes(mut self) -> Perfil {
        self.gestos.retain(|g| !matches!(g, Gesto::Golpe { .. }));
        if self.gestos.is_empty() {
            self.gestos = Perfil::default().gestos;
        }
        self.golpes.clear();
        self.folha_golpes = None;
        self.desloca = None;
        self
    }

    fn gesto_do_golpe(&self, i: usize) -> Gesto {
        let g = &self.golpes[i];
        Gesto::Golpe { i: i as u8, quadros: g.poses.len() as u16, fps: self.fps_golpes as u8, troca: g.troca, clones: g.clones }
    }
}

/// O que desenhar por cima da pose: deslocamento, escala (negativa = espelhado, ancorada nos pés), transparência e
/// efeitos (0 = desligado).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Efeito {
    pub dx: f32,
    pub dy: f32,
    pub escala_x: f32,
    pub escala_y: f32,
    pub alfa: f32,
    pub aura: f32,
    pub fumaca: f32,
    pub balao: Option<&'static str>,
    /// Side copies rendered behind the entity, 0 = disabled.
    pub clones: f32,
}

impl Default for Efeito {
    fn default() -> Efeito {
        Efeito { dx: 0.0, dy: 0.0, escala_x: 1.0, escala_y: 1.0, alfa: 1.0, aura: 0.0, fumaca: 0.0, balao: None, clones: 0.0 }
    }
}

impl Efeito {
    /// Nada muda na figurinha (só posição): dá para desenhar o quadro original sem copiar.
    pub fn so_posicao(&self) -> bool {
        self.escala_x == 1.0 && self.escala_y == 1.0 && self.alfa >= 1.0 && self.aura <= 0.0 && self.fumaca <= 0.0 && self.clones <= 0.0
    }
}

/// 0→1→0 em forma de arco (parábola do pulo).
fn arco(u: f32) -> f32 {
    4.0 * u * (1.0 - u)
}

impl Gesto {
    pub fn duracao_s(self) -> f32 {
        match self {
            Gesto::Pular => 1.15,
            Gesto::Girar => 1.2,
            Gesto::Espreguicar => 2.6,
            Gesto::Aura => 3.2,
            Gesto::Leap => 2.5,
            Gesto::Teleporte => 1.6,
            Gesto::Golpe { quadros, fps, .. } => quadros as f32 / fps.max(1) as f32,
        }
    }

    pub fn anim(self, t: f32) -> Anim {
        match self {
            Gesto::Pular => Anim::Pular,
            Gesto::Leap if t < 0.8 => Anim::Pular,
            Gesto::Leap => Anim::Acenar,
            Gesto::Golpe { .. } => Anim::Golpe,
            _ => Anim::Parado,
        }
    }

    /// Verdadeiro no instante em que o teleporte troca o pet de lugar (entre sumir e reaparecer).
    pub fn troca_lugar(self, antes: f32, depois: f32) -> bool {
        let meio = self.duracao_s() * 0.5;
        matches!(self, Gesto::Teleporte | Gesto::Golpe { troca: true, .. }) && antes < meio && depois >= meio
    }

    #[cfg(test)]
    pub fn efeito(self, t: f32) -> Efeito {
        self.efeito_com_altura(t, ALTURA_PULO_PX)
    }

    pub fn efeito_com_altura(self, t: f32, altura_pulo: f32) -> Efeito {
        let altura = clamp_finito(altura_pulo, ALTURA_PULO_MIN_PX, ALTURA_PULO_MAX_PX, ALTURA_PULO_PX);
        let u = (t / self.duracao_s()).clamp(0.0, 1.0);
        let base = Efeito::default();
        match self {
            Gesto::Pular => Efeito { dy: -altura * arco(u), ..base },
            Gesto::Girar => {
                // Saltinho duplo com virada limpa sem esmagar o sprite em 1px.
                let escala_x = if (0.25..0.75).contains(&u) { -1.0 } else { 1.0 };
                Efeito { dy: -10.0 * (u * TAU).sin().abs(), escala_x, ..base }
            }
            Gesto::Espreguicar => {
                let s = (u * PI).sin();
                Efeito { escala_x: 1.0 - ESTICADA * 0.5 * s, escala_y: 1.0 + ESTICADA * s, ..base }
            }
            Gesto::Aura => Efeito { aura: (u * PI).sin() * (0.75 + 0.25 * (u * PULSOS_AURA * TAU).cos()), ..base },
            Gesto::Leap => {
                // Hop with a clean mid-air flip, then land facing forward with a speech balloon.
                let no_ar = (t / 0.8).clamp(0.0, 1.0);
                let giro = if (0.35..0.75).contains(&no_ar) { -1.0 } else { 1.0 };
                let balao = (t >= 0.6).then_some("YAY!");
                Efeito { dy: -altura * 1.3 * arco(no_ar), escala_x: giro, balao, ..base }
            }
            Gesto::Teleporte => sumir_e_voltar(u),
            // O golpe já vem desenhado; só a troca de lugar e os clones são feitos aqui.
            Gesto::Golpe { troca: true, .. } => sumir_e_voltar(u),
            Gesto::Golpe { clones: true, .. } => {
                let surgindo = (u - CLONES_DE) / CLONES_SURGEM_EM;
                let puff = if surgindo >= 0.0 { (surgindo.min(1.0) * PI).sin() } else { 0.0 };
                Efeito { clones: surgindo.clamp(0.0, 1.0), fumaca: puff, ..base }
            }
            Gesto::Golpe { .. } => base,
        }
    }
}

/// Some numa fumaça, fica invisível no meio (quando troca de lugar) e reaparece.
fn sumir_e_voltar(u: f32) -> Efeito {
    let alfa = if u < SOME_ATE {
        1.0 - u / SOME_ATE
    } else if u < REAPARECE_DE {
        0.0
    } else {
        (u - REAPARECE_DE) / (1.0 - REAPARECE_DE)
    };
    Efeito { alfa, fumaca: (u * TAU).sin().abs().max(1.0 - alfa) * (1.0 - u * 0.3), ..Efeito::default() }
}

/// Altura do voo enquanto se desloca: decola, balança no ar e pousa ao chegar perto do alvo.
pub fn voo(desde_s: f32, falta_px: f32) -> Efeito {
    let subida = (desde_s / DECOLAGEM_S).min(1.0) * (falta_px.abs() / POUSO_PX).min(1.0);
    let balanco = (desde_s * BALANCO_VOO_HZ * TAU).sin() * BALANCO_VOO_PX;
    Efeito { dy: -(ALTURA_VOO_PX + balanco) * subida, ..Efeito::default() }
}

#[derive(Deserialize)]
struct PetJson {
    engine: Option<Extras>,
    #[serde(rename = "behaviorProfile")]
    behavior_profile: Option<PerfilJson>,
}

#[derive(Deserialize)]
struct Extras {
    perfil: Option<PerfilJson>,
    golpes: Option<GolpesJson>,
}

#[derive(Deserialize)]
struct GolpesJson {
    arquivo: String,
    fps: f32,
    lista: Vec<GolpeJson>,
}

#[derive(Deserialize)]
struct GolpeJson {
    nome: String,
    /// (pose, quadros segurando)
    seq: Vec<(u8, u16)>,
    #[serde(default)]
    troca: bool,
    #[serde(default)]
    clones: bool,
}

#[derive(Deserialize)]
struct PerfilJson {
    estilo: Option<String>,
    gestos: Option<Vec<String>>,
    velocidade: Option<f32>,
    #[serde(alias = "alturaPulo")]
    altura_pulo: Option<f32>,
    #[serde(alias = "frequenciaGesto")]
    frequencia_gesto: Option<f32>,
    fala: Option<String>,
}

fn clamp_finito(v: f32, min: f32, max: f32, padrao: f32) -> f32 {
    if v.is_finite() { v.clamp(min, max) } else { padrao }
}

fn estilo(nome: &str) -> Option<Estilo> {
    match nome {
        "andar" => Some(Estilo::Andar),
        "voar" => Some(Estilo::Voar),
        "teleporte" => Some(Estilo::Teleporte),
        _ => None,
    }
}

fn gesto(nome: &str, perfil: &Perfil) -> Option<Gesto> {
    match nome {
        "pular" => Some(Gesto::Pular),
        "girar" => Some(Gesto::Girar),
        "espreguicar" => Some(Gesto::Espreguicar),
        "aura" => Some(Gesto::Aura),
        "leap" => Some(Gesto::Leap),
        "teleporte" => Some(Gesto::Teleporte),
        _ => perfil.golpes.iter().position(|g| g.nome == nome).map(|i| perfil.gesto_do_golpe(i)),
    }
}

fn nome_estilo(e: Estilo) -> &'static str {
    match e {
        Estilo::Andar => "andar",
        Estilo::Voar => "voar",
        Estilo::Teleporte => "teleporte",
    }
}

/// Valida e expande a sequência de cada golpe em uma pose por quadro.
fn ler_golpes(j: GolpesJson, pasta: &Path) -> Result<(Vec<Golpe>, f32, String), String> {
    let erro = |m: String| format!("{}: golpes: {m}", pasta.display());
    if !FPS_GOLPE.contains(&j.fps) {
        return Err(erro(format!("fps fora de {FPS_GOLPE:?}: {}", j.fps)));
    }
    if j.lista.len() > u8::MAX as usize {
        return Err(erro("golpes demais".into()));
    }
    let golpes = j
        .lista
        .into_iter()
        .map(|g| {
            let total = g.seq.iter().try_fold(0usize, |acc, &(p, n)| {
                if p >= POSES_GOLPE {
                    return Err(erro(format!("{}: pose {p} não existe", g.nome)));
                }
                let prox = acc
                    .checked_add(n as usize)
                    .ok_or_else(|| erro(format!("{}: quadros em excesso", g.nome)))?;
                if prox > QUADROS_GOLPE_MAX {
                    return Err(erro(format!("{}: {prox} quadros", g.nome)));
                }
                Ok(prox)
            })?;
            if total == 0 {
                return Err(erro(format!("{}: 0 quadros", g.nome)));
            }
            let mut poses = Vec::with_capacity(total);
            for (p, n) in g.seq {
                poses.extend(std::iter::repeat_n(p, n as usize));
            }
            Ok(Golpe { nome: g.nome, poses, troca: g.troca, clones: g.clones })
        })
        .collect::<Result<_, _>>()?;
    Ok((golpes, j.fps, j.arquivo))
}

/// Perfil do `pet.json`; sem o bloco (ou sem o arquivo), o padrão. Nome desconhecido é erro (quem chama registra e
/// usa o padrão), para um erro de digitação não virar um pet parado sem ninguém saber por quê.
pub fn ler_perfil(pasta: &Path) -> Result<Perfil, String> {
    let Ok(texto) = std::fs::read_to_string(pasta.join("pet.json")) else { return Ok(Perfil::default()) };
    let json: PetJson = serde_json::from_str(texto.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{}: pet.json inválido: {e}", pasta.display()))?;
    let (golpes_json, perfil_json) = match json.engine {
        Some(extras) => (extras.golpes, extras.perfil.or(json.behavior_profile)),
        None => (None, json.behavior_profile),
    };
    let mut perfil = Perfil::default();
    if let Some(j) = golpes_json {
        let (golpes, fps, arquivo) = ler_golpes(j, pasta)?;
        perfil.golpes = golpes;
        perfil.fps_golpes = fps;
        perfil.folha_golpes = Some(arquivo);
    }
    let Some(p) = perfil_json else { return Ok(perfil) };
    if let Some(n) = p.estilo.as_deref() {
        perfil.estilo = estilo(n).ok_or_else(|| format!("{}: estilo desconhecido: {n}", pasta.display()))?;
    }
    if let Some(nomes) = p.gestos {
        perfil.gestos = nomes
            .iter()
            .map(|n| gesto(n, &perfil).ok_or_else(|| format!("{}: gesto desconhecido: {n}", pasta.display())))
            .collect::<Result<_, _>>()?;
    }
    if let Some(v) = p.velocidade {
        perfil.velocidade = clamp_finito(v, VELOCIDADE_MIN, VELOCIDADE_MAX, VELOCIDADE_PADRAO);
    }
    if let Some(a) = p.altura_pulo {
        perfil.altura_pulo = clamp_finito(a, ALTURA_PULO_MIN_PX, ALTURA_PULO_MAX_PX, ALTURA_PULO_PX);
    }
    if let Some(f) = p.frequencia_gesto {
        perfil.frequencia_gesto = clamp_finito(f, FREQUENCIA_GESTO_MIN, FREQUENCIA_GESTO_MAX, FREQUENCIA_GESTO_PADRAO);
    }
    if let Some(fala) = p.fala {
        let limpo = fala.trim();
        perfil.fala = (!limpo.is_empty()).then(|| limpo.to_string());
    }
    let nome = nome_estilo(perfil.estilo);
    perfil.desloca = perfil.golpes.iter().position(|g| g.nome == nome).map(|i| i as u8);
    Ok(perfil)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;

    fn pasta_com(nome: &str, json: &str) -> std::path::PathBuf {
        let p = pasta_temp(nome);
        std::fs::write(p.join("pet.json"), json).unwrap();
        p
    }

    #[test]
    fn pet_sem_perfil_usa_o_padrao() {
        let p = pasta_com("perfil-sem", r#"{"spritesheetPath":"f.webp"}"#);
        assert_eq!(ler_perfil(&p).unwrap(), Perfil::default());
    }

    #[test]
    fn le_estilo_e_gestos_do_pet_json() {
        let p = pasta_com("perfil-bot", r#"{"engine":{"perfil":{"estilo":"voar","gestos":["aura","girar"]}}}"#);
        let perfil = ler_perfil(&p).unwrap();
        assert_eq!((perfil.estilo, perfil.gestos), (Estilo::Voar, vec![Gesto::Aura, Gesto::Girar]));
    }

    #[test]
    fn campo_faltando_fica_com_o_padrao() {
        let p = pasta_com("perfil-parcial", r#"{"engine":{"perfil":{"estilo":"teleporte"}}}"#);
        assert_eq!(ler_perfil(&p).unwrap().gestos, Perfil::default().gestos);
    }

    #[test]
    fn nome_desconhecido_e_erro() {
        let p = pasta_com("perfil-errado", r#"{"engine":{"perfil":{"gestos":["unknown-action"]}}}"#);
        assert!(ler_perfil(&p).unwrap_err().contains("unknown-action"));
    }

    #[test]
    fn teleporte_e_gesto_valido_no_perfil() {
        let p = pasta_com("perfil-teleporte-gesto", r#"{"engine":{"perfil":{"gestos":["teleporte"]}}}"#);
        let perfil = ler_perfil(&p).unwrap();
        assert_eq!(perfil.gestos, vec![Gesto::Teleporte]);
    }

    const JSON_GOLPES: &str = r#"{"engine":{
        "golpes":{"arquivo":"actions.webp","fps":10,"lista":[
            {"nome":"beam","seq":[[0,3],[1,2]]},
            {"nome":"voar","seq":[[12,1],[13,1]]},
            {"nome":"blink","seq":[[8,4]],"troca":true},
            {"nome":"echo-clones","seq":[[4,10]],"clones":true}]},
        "perfil":{"estilo":"voar","gestos":["beam","blink","aura"]}}}"#;

    #[test]
    fn golpes_desenhados_entram_nos_gestos_pelo_nome() {
        let perfil = ler_perfil(&pasta_com("golpes-ok", JSON_GOLPES)).unwrap();
        assert_eq!(perfil.folha_golpes.as_deref(), Some("actions.webp"));
        assert_eq!(perfil.gestos[0], Gesto::Golpe { i: 0, quadros: 5, fps: 10, troca: false, clones: false });
        assert_eq!(perfil.gestos[0].duracao_s(), 0.5);
        assert_eq!(perfil.gestos[0].anim(0.0), Anim::Golpe);
        assert_eq!(perfil.gestos[2], Gesto::Aura);
    }

    #[test]
    fn golpe_com_o_nome_do_estilo_vira_o_deslocamento() {
        let perfil = ler_perfil(&pasta_com("golpes-desloca", JSON_GOLPES)).unwrap();
        assert_eq!(perfil.desloca, Some(1));
        let poses = (perfil.pose_golpe(1, 0.0, true), perfil.pose_golpe(1, 0.1, true), perfil.pose_golpe(1, 0.2, true));
        assert_eq!(poses, (12, 13, 12));
    }

    #[test]
    fn pose_do_golpe_segue_a_sequencia_e_segura_a_ultima() {
        let perfil = ler_perfil(&pasta_com("golpes-seq", JSON_GOLPES)).unwrap();
        assert_eq!(perfil.pose_golpe(0, 0.0, false), 0);
        assert_eq!(perfil.pose_golpe(0, 0.35, false), 1);
        assert_eq!(perfil.pose_golpe(0, 9.0, false), 1);
    }

    #[test]
    fn golpe_com_troca_some_e_muda_de_lugar_no_meio() {
        let perfil = ler_perfil(&pasta_com("golpes-troca", JSON_GOLPES)).unwrap();
        let g = perfil.gestos[1];
        let meio = g.duracao_s() / 2.0;
        assert!(g.troca_lugar(meio - 0.01, meio));
        assert_eq!(g.efeito(meio).alfa, 0.0);
    }

    #[test]
    fn echo_clones_faz_os_clones_aparecerem() {
        let perfil = ler_perfil(&pasta_com("golpes-clones", JSON_GOLPES)).unwrap();
        let g = perfil.gesto_do_golpe(3);
        assert_eq!(g.efeito(0.0).clones, 0.0);
        assert_eq!(g.efeito(g.duracao_s() * 0.9).clones, 1.0);
    }

    #[test]
    fn pose_inexistente_na_folha_e_erro() {
        let json = r#"{"engine":{"golpes":{"arquivo":"g.webp","fps":12,"lista":[{"nome":"x","seq":[[16,2]]}]}}}"#;
        assert!(ler_perfil(&pasta_com("golpes-pose", json)).unwrap_err().contains("pose 16"));
    }

    #[test]
    fn sem_golpes_volta_aos_gestos_procedurais() {
        let perfil = ler_perfil(&pasta_com("golpes-sem", JSON_GOLPES)).unwrap().sem_golpes();
        assert_eq!(perfil.gestos, vec![Gesto::Aura]);
        assert_eq!((perfil.desloca, perfil.folha_golpes), (None, None));
    }

    #[test]
    fn pulo_sobe_e_volta_ao_chao() {
        let g = Gesto::Pular;
        assert_eq!(g.efeito(0.0).dy, 0.0);
        assert_eq!(g.efeito(g.duracao_s() / 2.0).dy, -ALTURA_PULO_PX);
        assert_eq!(g.efeito(g.duracao_s()).dy, 0.0);
    }

    #[test]
    fn giro_fica_de_costas_no_meio_e_volta_de_frente() {
        let g = Gesto::Girar;
        assert!(g.efeito(g.duracao_s() / 2.0).escala_x < -0.99);
        assert!(g.efeito(g.duracao_s()).escala_x > 0.99);
    }

    #[test]
    fn teleporte_some_troca_de_lugar_no_meio_e_reaparece() {
        let g = Gesto::Teleporte;
        let meio = g.duracao_s() / 2.0;
        assert_eq!(g.efeito(meio).alfa, 0.0);
        assert!(g.efeito(meio).fumaca > 0.5);
        assert!(g.troca_lugar(meio - 0.01, meio));
        assert!(!g.troca_lugar(meio, meio + 0.01));
        assert_eq!(g.efeito(g.duracao_s()).alfa, 1.0);
    }

    #[test]
    fn leap_mostra_o_balao_depois_do_pulo() {
        let g = Gesto::Leap;
        assert_eq!(g.efeito(0.1).balao, None);
        assert_eq!(g.efeito(1.5).balao, Some("YAY!"));
        assert_eq!(g.efeito(1.5).dy, 0.0);
    }

    #[test]
    fn voo_decola_e_pousa_perto_do_alvo() {
        assert_eq!(voo(0.0, 500.0).dy, 0.0);
        assert!(voo(1.0, 500.0).dy < -ALTURA_VOO_PX + BALANCO_VOO_PX + 0.1);
        assert_eq!(voo(3.0, 0.0).dy, 0.0);
    }

    #[test]
    fn efeito_so_de_posicao_nao_copia_a_figurinha() {
        assert!(Gesto::Pular.efeito(0.3).so_posicao());
        assert!(!Gesto::Girar.efeito(0.3).so_posicao());
    }

    #[test]
    fn perfil_le_campos_comportamentais_e_padroes() {
        let padrao = Perfil::default();
        assert_eq!((padrao.velocidade, padrao.altura_pulo, padrao.frequencia_gesto), (1.0, 24.0, 1.0));
        assert_eq!(padrao.fala, None);

        let p = pasta_com(
            "perfil-campos",
            r#"{"engine":{"perfil":{"estilo":"voar","gestos":["teleporte","pular"],"velocidade":1.25,"altura_pulo":34.0,"frequencia_gesto":1.1,"fala":" HELLO BOT. "}}}"#,
        );
        let perfil = ler_perfil(&p).unwrap();
        assert_eq!(perfil.estilo, Estilo::Voar);
        assert_eq!(perfil.gestos, vec![Gesto::Teleporte, Gesto::Pular]);
        assert_eq!(perfil.velocidade, 1.25);
        assert_eq!(perfil.altura_pulo, 34.0);
        assert_eq!(perfil.frequencia_gesto, 1.1);
        assert_eq!(perfil.fala.as_deref(), Some("HELLO BOT."));
    }

    #[test]
    fn perfil_usa_alias_behavior_profile_quando_engine_perfil_ausente() {
        let p_raiz = pasta_com(
            "perfil-alias-raiz",
            r#"{"behaviorProfile":{"estilo":"voar","gestos":["pular"],"velocidade":1.8,"altura_pulo":40.0,"frequencia_gesto":2.0,"fala":"VOANDO!"}}"#,
        );
        let perfil = ler_perfil(&p_raiz).unwrap();
        assert_eq!(perfil.estilo, Estilo::Voar);
        assert_eq!(perfil.velocidade, 1.8);
        assert_eq!(perfil.altura_pulo, 40.0);
        assert_eq!(perfil.frequencia_gesto, 2.0);
        assert_eq!(perfil.fala.as_deref(), Some("VOANDO!"));

        let p_prioridade = pasta_com(
            "perfil-alias-prioridade",
            r#"{"behaviorProfile":{"velocidade":2.0,"fala":"ALIAS"},"engine":{"perfil":{"velocidade":0.7,"fala":"ENGINE"}}}"#,
        );
        let perfil_p = ler_perfil(&p_prioridade).unwrap();
        assert_eq!(perfil_p.velocidade, 0.7);
        assert_eq!(perfil_p.fala.as_deref(), Some("ENGINE"));
    }

    #[test]
    fn perfil_limita_valores_fora_da_faixa() {
        let p_alto = pasta_com(
            "perfil-clamp-alto",
            r#"{"engine":{"perfil":{"velocidade":9.9,"altura_pulo":120.0,"frequencia_gesto":10.0,"fala":"   "}}}"#,
        );
        let alto = ler_perfil(&p_alto).unwrap();
        assert_eq!(alto.velocidade, 2.2);
        assert_eq!(alto.altura_pulo, 48.0);
        assert_eq!(alto.frequencia_gesto, 2.5);
        assert_eq!(alto.fala, None);

        let p_baixo = pasta_com(
            "perfil-clamp-baixo",
            r#"{"behaviorProfile":{"velocidade":0.05,"altura_pulo":1.0,"frequencia_gesto":0.01}}"#,
        );
        let baixo = ler_perfil(&p_baixo).unwrap();
        assert_eq!(baixo.velocidade, 0.4);
        assert_eq!(baixo.altura_pulo, 8.0);
        assert_eq!(baixo.frequencia_gesto, 0.4);
    }

    #[test]
    fn efeito_com_altura_escala_pulo_e_preserva_padrao() {
        let g = Gesto::Pular;
        let meio = g.duracao_s() / 2.0;
        assert_eq!(g.efeito(meio).dy, g.efeito_com_altura(meio, 24.0).dy);
        assert_eq!(g.efeito_com_altura(meio, 40.0).dy, -40.0);
        assert_eq!(g.efeito_com_altura(meio, 100.0).dy, -48.0);
        assert_eq!(g.efeito_com_altura(meio, 2.0).dy, -8.0);
        assert_eq!(Gesto::Leap.efeito_com_altura(0.4, 40.0).dy, -40.0 * 1.3);
    }

    #[test]
    fn girar_e_leap_nunca_esmagam_escala_horizontal_como_papel() {
        for g in [Gesto::Girar, Gesto::Leap] {
            let dur = g.duracao_s();
            for i in 0..=24 {
                let t = dur * (i as f32 / 24.0);
                let ex = g.efeito(t).escala_x;
                assert!(ex.abs() >= 0.9, "gesto={g:?} t={t} escala_x={ex}");
            }
        }
    }

    #[test]
    fn rejeita_seq_gigante_antes_de_alocar() {
        let pares = std::iter::repeat_n("[0,65535]", 128).collect::<Vec<_>>().join(",");
        let json = format!(r#"{{"engine":{{"golpes":{{"arquivo":"g.webp","fps":12,"lista":[{{"nome":"dos","seq":[{pares}]}}]}}}}}}"#);
        let err = ler_perfil(&pasta_com("golpes-dos", &json)).unwrap_err();
        assert!(err.contains("quadros"), "{err}");
    }

    #[test]
    fn pose_golpe_com_poses_vazio_retorna_zero() {
        let p = Perfil {
            golpes: vec![Golpe { nome: "vazio".into(), poses: Vec::new(), troca: false, clones: false }],
            ..Perfil::default()
        };
        assert_eq!(p.pose_golpe(0, 0.5, true), 0);
        assert_eq!(p.pose_golpe(0, 0.5, false), 0);
    }
}
