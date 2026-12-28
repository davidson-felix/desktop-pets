use crate::atlas::{self, Anim, Atlas, Quadro};
use crate::bandeja::{Bandeja, Comando, EstadoMenu, PetAtivoMenu};
use crate::catalogo;
use crate::efeitos::{self, ScratchEfeitos};
use crate::especial::{self, InfoDanca};
use crate::eventos::{LeitorEventos, Reacao};
use crate::flyout::FlyoutBandeja;
use crate::galeria::{self, ResultadoGaleria};
use crate::gesto::{self, Efeito, Perfil};
use crate::janela::{self, EventoEntrada, Janela, JanelaHost};
use crate::movimento::{Limites, Pet, LARGURA_CANTINHO_PX};
use crate::selo::{Marca, Status};
use crate::sistema::{Area, BordaJanela, MedidorCpu, MonitorInfo, RastreadorJanelaAtiva, Telemetria};
use crate::{config, log, sistema};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const INTERVALO_EVENTOS: Duration = Duration::from_millis(500);
const INTERVALO_TELA_CHEIA: Duration = Duration::from_secs(1);
const INTERVALO_AREA: Duration = Duration::from_secs(5);
const INTERVALO_TELEMETRIA: Duration = Duration::from_secs(2);
const INTERVALO_TOOLTIP_IPC: Duration = Duration::from_secs(10);
const INTERVALO_CURSOR: Duration = Duration::from_millis(60);
const INTERVALO_JANELA: Duration = Duration::from_millis(120);
const COOLDOWN_ENCONTRO: Duration = Duration::from_secs(25);
const ESPERA_OCULTO: Duration = Duration::from_millis(1000);
const ESPERA_MAX_ATIVO_MS: u64 = 500;
const DT_MAXIMO_S: f32 = 0.25;
const ESPACAMENTO_INICIAL_PX: f32 = 80.0;
const FPS_CELEBRACAO_LINHA11: f32 = 4.5;
const DURACAO_BALAO_S: f32 = 2.5;
const ESCALA_TELA_MAX: f32 = 1.5;

pub struct Caminhos {
    pub pets: PathBuf,
    pub eventos: PathBuf,
    pub config: PathBuf,
    pub log: PathBuf,
    pub miniaturas: PathBuf,
    pub cache_atlas: PathBuf,
}

impl Caminhos {
    pub fn do_usuario() -> Result<Caminhos, String> {
        let casa = std::env::var_os("USERPROFILE").map(PathBuf::from).ok_or("USERPROFILE não definido")?;
        Ok(Caminhos {
            pets: casa.join(".desktop-pets").join("pets"),
            eventos: casa.join(".desktop-pets").join("events"),
            config: casa.join(".desktop-pets").join("config.json"),
            log: casa.join(".desktop-pets").join("log.txt"),
            miniaturas: casa.join(".desktop-pets").join("miniaturas"),
            cache_atlas: casa.join(".desktop-pets").join("cache-atlas"),
        })
    }
}

fn agora_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn limitar_escala_tela(escala_cfg: f32, fator_dpi: f32) -> f32 {
    (escala_cfg * fator_dpi).clamp(0.25, ESCALA_TELA_MAX)
}

/// Physical pixel scale: config stores the logical scale and monitor DPI multiplies it safely.
fn escala_tela(cfg: &config::Config) -> f32 {
    limitar_escala_tela(cfg.escala, sistema::fator_dpi())
}

fn calcular_espera_olhar_ms(espera_atual_ms: u64, algum_pode_olhar: bool) -> u64 {
    if algum_pode_olhar {
        espera_atual_ms.min(INTERVALO_CURSOR.as_millis() as u64)
    } else {
        espera_atual_ms
    }
}

fn bytes_atlases_unicos<'a>(atlases: impl IntoIterator<Item = &'a Arc<Atlas>>) -> usize {
    let mut vistos: HashSet<*const Atlas> = HashSet::new();
    let mut total = 0usize;
    for a in atlases {
        if vistos.insert(Arc::as_ptr(a)) {
            total += a.bytes_em_memoria();
        }
    }
    total
}

fn borda_no_monitor(borda: Option<BordaJanela>, area: &Area) -> Option<BordaJanela> {
    let b = borda?;
    if b.direita <= area.esquerda || b.esquerda >= area.direita || b.topo < area.topo || b.topo > area.base {
        return None;
    }
    Some(BordaJanela {
        esquerda: b.esquerda.max(area.esquerda),
        direita: b.direita.min(area.direita),
        topo: b.topo,
    })
}

fn candidatos_config_rapidos(cfg: &config::Config, pets_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !cfg.pets_ativos.is_empty() {
        for id in &cfg.pets_ativos {
            if out.len() >= config::MAX_PETS {
                break;
            }
            if pets_dir.join(id).join("pet.json").is_file() {
                out.push(id.clone());
            }
        }
    }
    if out.is_empty() {
        if let Some(id) = &cfg.pet {
            if pets_dir.join(id).join("pet.json").is_file() {
                out.push(id.clone());
            }
        }
    }
    out
}

fn aplicar_soltar_na_config(
    cfg: &mut config::Config,
    grudou: bool,
    x: f32,
    posicao_solta: Option<(f32, f32)>,
) {
    if grudou {
        cfg.ancora_x = Some(x);
        cfg.solto = None;
    } else {
        cfg.solto = posicao_solta;
    }
}

/// Perfil do pet e as poses dos golpes; com erro no `pet.json` ou na folha, registra e segue sem aquilo.
fn perfil(pasta: &Path, escala: f32) -> (Perfil, Vec<Quadro>) {
    let perfil = gesto::ler_perfil(pasta).unwrap_or_else(|e| {
        log::registrar(&e);
        Perfil::default()
    });
    let Some(arquivo) = perfil.folha_golpes.clone() else { return (perfil, Vec::new()) };
    match especial::carregar_golpes(pasta, &arquivo, escala) {
        Ok(poses) => (perfil, poses),
        Err(e) => {
            log::registrar(&e);
            (perfil.sem_golpes(), Vec::new())
        }
    }
}

fn limites_para_borda(
    largura: u32,
    altura: u32,
    area: &Area,
    borda: Option<BordaJanela>,
    cantinho: bool,
    ancora_x: Option<f32>,
    fator_dpi: f32,
) -> Limites {
    let borda = borda_no_monitor(borda, area);
    if let Some(b) = borda {
        let esquerda = b.esquerda as f32;
        let direita = (b.direita - largura as i32).max(b.esquerda) as f32;
        let (x_min, x_max) = if cantinho {
            let meia = LARGURA_CANTINHO_PX * fator_dpi / 2.0;
            let centro = ancora_x
                .unwrap_or(direita - meia)
                .clamp(esquerda + meia, (direita - meia).max(esquerda + meia));
            ((centro - meia).max(esquerda), (centro + meia).min(direita))
        } else {
            (esquerda, direita)
        };
        Limites {
            x_min,
            x_max,
            chao: (b.topo - altura as i32) as f32,
            esquerda,
            direita,
            topo: area.topo as f32,
        }
    } else {
        let mut lim = Limites::da_area(area, largura, altura, cantinho, ancora_x);
        if cantinho {
            let meia = LARGURA_CANTINHO_PX * fator_dpi / 2.0;
            let centro = ancora_x
                .unwrap_or(lim.direita - meia)
                .clamp(lim.esquerda + meia, (lim.direita - meia).max(lim.esquerda + meia));
            lim.x_min = (centro - meia).max(lim.esquerda);
            lim.x_max = (centro + meia).min(lim.direita);
        }
        lim
    }
}

fn limites_instancia(
    atlas: &Atlas,
    area: &Area,
    borda: Option<BordaJanela>,
    cantinho: bool,
    ancora_x: Option<f32>,
    fator_dpi: f32,
) -> Limites {
    let q = atlas.quadro(Anim::Parado, 0);
    limites_para_borda(q.largura, q.altura, area, borda, cantinho, ancora_x, fator_dpi)
}

/// Tenta o preferido e depois os demais; pets quebrados vão para o log e são pulados.
fn carregar_primeiro(
    pasta: &Path,
    cache_atlas: &Path,
    preferido: Option<String>,
    pets: &[String],
    escala: f32,
) -> Option<(String, Arc<Atlas>)> {
    let ordem = preferido.iter().chain(pets.iter().filter(|p| Some(*p) != preferido.as_ref()));
    for id in ordem {
        match atlas::carregar_com_cache(&pasta.join(id), cache_atlas, escala) {
            Ok(a) => return Some((id.clone(), Arc::new(a))),
            Err(e) => log::registrar(&e),
        }
    }
    None
}

const MAX_FALA_CHARS: usize = 22;

fn formatar_fala(fala: &str) -> Option<String> {
    let limpo = fala.trim();
    if limpo.is_empty() {
        return None;
    }
    Some(limpo.chars().take(MAX_FALA_CHARS).collect())
}

fn resolver_fala_celebracao(
    balao_explicito: Option<&str>,
    fala_celebracao: Option<String>,
    fala_perfil: Option<&str>,
) -> Option<String> {
    balao_explicito
        .and_then(formatar_fala)
        .or_else(|| fala_celebracao.as_deref().and_then(formatar_fala))
        .or_else(|| fala_perfil.and_then(formatar_fala))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum MarcaChave {
    Selo(crate::selo::Selo),
    Balao(usize, u64),
}

fn marca_chave(marca: Option<Marca<'_>>) -> Option<MarcaChave> {
    marca.map(|m| match m {
        Marca::Selo(s) => MarcaChave::Selo(s),
        Marca::Balao(t) => {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in t.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            MarcaChave::Balao(t.len(), h)
        }
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct EstadoVisual {
    anim: Anim,
    quadro_id: usize,
    efeito_chave: (u32, u32, u32, u32, u32, u32),
    marca: Option<MarcaChave>,
}

fn chave_efeito(e: &Efeito) -> (u32, u32, u32, u32, u32, u32) {
    if e.so_posicao() {
        (0, 0, 0, 0, 0, 0)
    } else {
        (
            e.escala_x.to_bits(),
            e.escala_y.to_bits(),
            e.clones.to_bits(),
            e.aura.to_bits(),
            e.alfa.to_bits(),
            e.fumaca.to_bits(),
        )
    }
}

fn fumaca_ativa(e: &Efeito) -> bool {
    !e.so_posicao() && e.fumaca > 0.0
}

fn formatar_telemetria(
    t: Telemetria,
    tex: usize,
    bytes_atlas: usize,
    pausado: bool,
    tela_cheia: bool,
    fantasma: bool,
) -> String {
    let estado = if pausado {
        "Pausado"
    } else if tela_cheia {
        "Tela cheia"
    } else if fantasma {
        "Fantasma"
    } else {
        "Ativo"
    };
    let tex_mb = bytes_atlas as f32 / (1024.0 * 1024.0);
    format!("Desktop Pets · {:.1} MB RAM · {:.1}% CPU · {} tex ({:.1} MB) · {}", t.ram_mb, t.cpu_pct, tex, tex_mb, estado)
}

fn formatar_resumo_menu(t: Telemetria) -> String {
    format!("Desktop Pets · {:.1} MB · {:.1}% CPU", t.ram_mb, t.cpu_pct)
}

fn contar_texturas(tem_danca: bool, tem_golpes: bool) -> usize {
    1 + usize::from(tem_danca) + usize::from(tem_golpes)
}

struct InstanciaPet {
    uid: usize,
    pet_id: String,
    nome: String,
    atlas: Arc<Atlas>,
    info_danca: Option<InfoDanca>,
    /// Só existe enquanto o pet dança/comemora com folha externa; liberado assim que termina.
    danca: Option<Vec<Quadro>>,
    /// As 16 poses da folha de golpes do pet (vazio = sem golpes desenhados).
    golpes: Vec<Quadro>,
    /// Quadro com o efeito do gesto aplicado; reaproveitado para não alocar a cada desenho.
    com_efeito: Quadro,
    scratch: ScratchEfeitos,
    relogio_s: f32,
    janela: Janela,
    pet: Pet,
    status: Status,
    ancora_x: Option<f32>,
    area_monitor: Area,
    fator_dpi: f32,
    lim: Limites,
    balao_extra: Option<(String, f32)>,
    ultimo_visual: Option<EstadoVisual>,
    ultima_pos: Option<(i32, i32)>,
}

impl InstanciaPet {
    fn criar(
        c: &Caminhos,
        cfg: &config::Config,
        monitor: MonitorInfo,
        borda: Option<BordaJanela>,
        uid: usize,
        pet_id: String,
        atlas: Arc<Atlas>,
        idx: usize,
        total_inicial: usize,
    ) -> Result<InstanciaPet, String> {
        let q = atlas.quadro(Anim::Parado, 0);
        let mut janela = Janela::criar(uid, q.largura, q.altura)?;
        janela.definir_fantasma(cfg.fantasma);
        let fator_dpi = (monitor.dpi as f32 / 96.0).max(1.0);
        let area = monitor.work_area;
        let lim_base = limites_instancia(&atlas, &area, borda, cfg.cantinho, cfg.ancora_x, fator_dpi);
        let (ancora_x, lim) = if total_inicial == 1 {
            (cfg.ancora_x, lim_base)
        } else {
            let x0 = (lim_base.x_max - idx as f32 * ESPACAMENTO_INICIAL_PX * fator_dpi)
                .clamp(lim_base.x_min, lim_base.x_max.max(lim_base.x_min));
            (Some(x0), limites_instancia(&atlas, &area, borda, cfg.cantinho, Some(x0), fator_dpi))
        };
        let semente = agora_ms().wrapping_add((uid as u64 + 1).wrapping_mul(7919));
        let mut pet = Pet::novo(&lim, semente);
        pet.definir_gravidade(cfg.gravidade);
        if total_inicial == 1 {
            if !cfg.gravidade {
                if let Some((x, y)) = cfg.solto {
                    pet.colocar_solto(x, y);
                }
            }
        } else if let Some(x0) = ancora_x {
            pet.definir_x(x0);
        }
        let pasta_pet = c.pets.join(&pet_id);
        let info_danca = especial::info_celebracao(&pasta_pet);
        let (p, golpes) = perfil(&pasta_pet, escala_tela(cfg));
        pet.definir_perfil(p);
        pet.definir_modo_foco(cfg.modo_foco);
        pet.definir_comemoracao_aleatoria(cfg.comemoracao_aleatoria);
        let nome = catalogo::nome(&c.pets, &pet_id);
        Ok(InstanciaPet {
            uid,
            pet_id,
            nome,
            atlas,
            info_danca,
            danca: None,
            golpes,
            com_efeito: Quadro { largura: 0, altura: 0, bgra: Vec::new() },
            scratch: ScratchEfeitos::default(),
            relogio_s: 0.0,
            janela,
            pet,
            status: Status::default(),
            ancora_x,
            area_monitor: area,
            fator_dpi,
            lim,
            balao_extra: None,
            ultimo_visual: None,
            ultima_pos: None,
        })
    }

    fn recalcular_limites(&mut self, borda: Option<BordaJanela>, cantinho: bool) {
        self.lim = limites_instancia(
            &self.atlas,
            &self.area_monitor,
            borda,
            cantinho,
            self.ancora_x,
            self.fator_dpi,
        );
    }

    fn atualizar_monitor_por_ponto(&mut self, x: i32, y: i32, borda: Option<BordaJanela>, cantinho: bool) {
        let mon = sistema::monitor_do_ponto(x, y);
        self.area_monitor = mon.work_area;
        self.fator_dpi = (mon.dpi as f32 / 96.0).max(1.0);
        self.recalcular_limites(borda, cantinho);
    }

    /// Carrega a dança/celebração externa sob demanda e começa a tocar.
    fn dancar(&mut self, pets_dir: &Path, escala: f32) -> bool {
        let Some(mut info) = self.info_danca.clone() else { return false };
        if self.danca.is_none() {
            match especial::carregar_danca_resolvendo(&pets_dir.join(&self.pet_id), &mut info, escala) {
                Ok(q) => {
                    self.danca = Some(q);
                    self.info_danca = Some(info.clone());
                    self.ultimo_visual = None;
                }
                Err(e) => {
                    log::registrar(&e);
                    self.info_danca = None;
                    return false;
                }
            }
        }
        self.pet.dancar(info.duracao_s(), info.fps);
        true
    }

    /// Backward-compatible celebration lookup: 1) external sheet (`celebration` / `engine.danca` / `celebration.webp`),
    /// 2) linha 11 embutida (`Anim::Celebrar`), 3) fallback `Anim::Pular`.
    fn comemorar(&mut self, pets_dir: &Path, escala: f32, balao: Option<&str>) {
        let pasta_pet = pets_dir.join(&self.pet_id);
        if self.info_danca.is_none() {
            self.info_danca = especial::info_celebracao(&pasta_pet);
        }
        let balao_efetivo = resolver_fala_celebracao(
            balao,
            especial::fala_celebracao(&pasta_pet),
            self.pet.perfil().fala.as_deref(),
        );
        let duracao = if self.dancar(pets_dir, escala) {
            self.info_danca.as_ref().map_or(DURACAO_BALAO_S, InfoDanca::duracao_s)
        } else if !self.atlas.quadros_celebracao().is_empty() {
            let n = self.atlas.quadros_celebracao().len() as f32;
            let d = (n / FPS_CELEBRACAO_LINHA11).max(2.0);
            self.pet.comemorar_nativo(d, FPS_CELEBRACAO_LINHA11, true);
            d
        } else {
            self.pet.reagir(Reacao::Comemorar);
            DURACAO_BALAO_S
        };
        if let Some(texto) = balao_efetivo {
            self.balao_extra = Some((texto, duracao.max(DURACAO_BALAO_S)));
            self.ultimo_visual = None;
        }
    }

    fn texturas_ativas(&self) -> usize {
        contar_texturas(self.danca.is_some(), !self.golpes.is_empty())
    }

    fn esconder(&mut self) {
        self.janela.mostrar(false);
        self.ultimo_visual = None;
        self.ultima_pos = None;
    }

    /// Avança física/animação e atualiza a janela usando dirty-frame (pula ou move só posição quando possível).
    fn passo_e_desenhar(&mut self, dt: f32) -> u64 {
        let pose = self.pet.passo(dt, &self.lim);
        if !self.pet.dancando() && self.danca.is_some() {
            self.danca = None;
            self.ultimo_visual = None;
        }
        if let Some((_, resta)) = &mut self.balao_extra {
            *resta -= dt;
            if *resta <= 0.0 {
                self.balao_extra = None;
            }
        }
        self.relogio_s += dt;
        let selo = self.status.passo(dt);
        let marca = pose
            .efeito
            .balao
            .or_else(|| self.balao_extra.as_ref().map(|(t, _)| t.as_str()))
            .map(Marca::Balao)
            .or(selo.map(Marca::Selo));
        let q_origem = match (&self.danca, pose.anim) {
            (Some(d), Anim::Dancar) => &d[pose.quadro.min(d.len() - 1)],
            (_, Anim::Golpe) if !self.golpes.is_empty() => &self.golpes[pose.quadro.min(self.golpes.len() - 1)],
            (_, Anim::Olhar) => self.atlas.quadro_olhar(pose.quadro).unwrap_or_else(|| self.atlas.quadro(Anim::Parado, 0)),
            _ => self.atlas.quadro(pose.anim, pose.quadro),
        };
        let (x, y) = (
            pose.x + (pose.efeito.dx * self.fator_dpi).round() as i32,
            pose.y + (pose.efeito.dy * self.fator_dpi).round() as i32,
        );
        let tem_fumaca = fumaca_ativa(&pose.efeito);
        let visual = EstadoVisual {
            anim: pose.anim,
            quadro_id: q_origem as *const Quadro as usize,
            efeito_chave: chave_efeito(&pose.efeito),
            marca: marca_chave(marca),
        };
        if !tem_fumaca && self.ultimo_visual == Some(visual) {
            if self.ultima_pos != Some((x, y)) {
                self.janela.mover(x, y);
                self.ultima_pos = Some((x, y));
            }
        } else {
            let q = if pose.efeito.so_posicao() {
                q_origem
            } else {
                efeitos::aplicar_com_scratch(q_origem, &pose.efeito, self.relogio_s, &mut self.com_efeito, &mut self.scratch);
                &self.com_efeito
            };
            self.janela.desenhar(q, x, y, marca);
            self.ultimo_visual = if tem_fumaca { None } else { Some(visual) };
            self.ultima_pos = Some((x, y));
        }
        pose.espera_ms.max(1) as u64
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModoGaleria {
    Trocar,
    Adicionar,
    Importar,
}

fn carregar_atlas_compartilhado(
    cache: &mut Vec<(String, Arc<Atlas>)>,
    pets_dir: &Path,
    cache_atlas: &Path,
    id: &str,
    escala: f32,
) -> Result<Arc<Atlas>, String> {
    if let Some((_, existente)) = cache.iter().find(|(cid, _)| cid == id) {
        return Ok(Arc::clone(existente));
    }
    let novo = Arc::new(atlas::carregar_com_cache(&pets_dir.join(id), cache_atlas, escala)?);
    cache.push((id.to_string(), Arc::clone(&novo)));
    Ok(novo)
}

pub struct App {
    c: Caminhos,
    cfg: config::Config,
    host: JanelaHost,
    bandeja: Bandeja,
    flyout: FlyoutBandeja,
    atalho_erro: Option<u32>,
    iniciar_com_windows: bool,
    rastreador: RastreadorJanelaAtiva,
    ultima_borda: Option<BordaJanela>,
    instancias: Vec<InstanciaPet>,
    proximo_uid: usize,
    leitor: LeitorEventos,
    pausado: bool,
    tela_cheia: bool,
    medidor_cpu: MedidorCpu,
    telemetria: Telemetria,
    t_eventos: Instant,
    t_tela_cheia: Instant,
    t_area: Instant,
    t_telemetria: Instant,
    t_cursor: Instant,
    t_janela: Instant,
    ultima_telemetria_tooltip: Instant,
    ultimo_estado_tooltip: (bool, bool, bool, usize, usize),
    ultimo_encontro: Option<Instant>,
    ultimo: Instant,
    proxima_frame: Instant,
    ultimo_tooltip: String,
    galeria_minimizada: bool,
    galeria_modo_adicionar: bool,
}

impl App {
    pub fn iniciar(c: Caminhos) -> Result<App, String> {
        let cfg = config::ler(&c.config);
        let mut host = JanelaHost::criar()?;
        let atalho_erro = host.registrar_atalho(cfg.atalho_comemorar).err();
        let mut bandeja = Bandeja::criar_com_icone(host.hwnd(), cfg.icone)?;
        let flyout = FlyoutBandeja::novo(host.hwnd());
        let iniciar_com_windows = sistema::iniciar_com_windows();
        let rastreador = if cfg.sentar_janela_ativa {
            RastreadorJanelaAtiva::novo()
        } else {
            RastreadorJanelaAtiva::vazio()
        };
        let escala = escala_tela(&cfg);

        // Caminho rápido: tenta os pets configurados diretamente sem varrer todas as pastas.
        let desejados = candidatos_config_rapidos(&cfg, &c.pets);
        let mut cache_atlases: Vec<(String, Arc<Atlas>)> = Vec::new();
        let mut carregados: Vec<(String, Arc<Atlas>)> = Vec::new();
        for id in &desejados {
            match carregar_atlas_compartilhado(&mut cache_atlases, &c.pets, &c.cache_atlas, id, escala) {
                Ok(a) => carregados.push((id.clone(), a)),
                Err(e) => log::registrar(&e),
            }
        }
        if carregados.is_empty() {
            let pets = config::listar_pets(&c.pets);
            let ativos = cfg.ativos(&pets);
            for id in &ativos {
                match carregar_atlas_compartilhado(&mut cache_atlases, &c.pets, &c.cache_atlas, id, escala) {
                    Ok(a) => carregados.push((id.clone(), a)),
                    Err(e) => log::registrar(&e),
                }
            }
            if carregados.is_empty() {
                let preferido = config::escolher_pet(&cfg, &pets);
                let primeiro = carregar_primeiro(&c.pets, &c.cache_atlas, preferido, &pets, escala)
                    .ok_or_else(|| format!("Nenhum pet válido em {}", c.pets.display()))?;
                carregados.push(primeiro);
            }
        }

        let monitor_inicial = if carregados.len() == 1 && !cfg.gravidade {
            if let Some((sx, sy)) = cfg.solto {
                sistema::monitor_do_ponto(sx.round() as i32, sy.round() as i32)
            } else {
                sistema::monitor_da_janela(host.hwnd())
            }
        } else {
            sistema::monitor_da_janela(host.hwnd())
        };
        let altura_ref = carregados[0].1.quadro(Anim::Parado, 0).altura as i32;
        let ultima_borda = if cfg.sentar_janela_ativa {
            rastreador.borda_ativa(&monitor_inicial.work_area, altura_ref)
        } else {
            None
        };

        let total_inicial = carregados.len();
        let mut instancias = Vec::with_capacity(total_inicial);
        let mut proximo_uid = 0usize;
        for (idx, (pet_id, atlas)) in carregados.into_iter().enumerate() {
            let uid = proximo_uid;
            proximo_uid += 1;
            instancias.push(InstanciaPet::criar(
                &c,
                &cfg,
                monitor_inicial,
                ultima_borda,
                uid,
                pet_id,
                atlas,
                idx,
                total_inicial,
            )?);
        }

        let leitor = LeitorEventos::novo(c.eventos.clone(), agora_ms());
        let mut medidor_cpu = MedidorCpu::novo();
        let telemetria = medidor_cpu.ler();
        let tex: usize = instancias.iter().map(InstanciaPet::texturas_ativas).sum();
        let bytes_atlas = bytes_atlases_unicos(instancias.iter().map(|i| &i.atlas));
        let ultimo_tooltip = formatar_telemetria(telemetria, tex, bytes_atlas, false, false, cfg.fantasma);
        bandeja.atualizar_tooltip(&ultimo_tooltip);
        let fantasma_inicial = cfg.fantasma;

        let agora = Instant::now();
        Ok(App {
            c,
            cfg,
            host,
            bandeja,
            flyout,
            atalho_erro,
            iniciar_com_windows,
            rastreador,
            ultima_borda,
            instancias,
            proximo_uid,
            leitor,
            pausado: false,
            tela_cheia: false,
            medidor_cpu,
            telemetria,
            t_eventos: agora,
            t_tela_cheia: agora,
            t_area: agora,
            t_telemetria: agora,
            t_cursor: agora,
            t_janela: agora,
            ultima_telemetria_tooltip: agora,
            ultimo_estado_tooltip: (false, false, fantasma_inicial, tex, bytes_atlas),
            ultimo_encontro: None,
            ultimo: agora,
            proxima_frame: agora,
            ultimo_tooltip,
            galeria_minimizada: false,
            galeria_modo_adicionar: false,
        })
    }

    pub fn rodar(mut self) {
        while janela::processar_mensagens() {
            let (continuar, acordar_ja) = self.tratar_entrada();
            if !continuar {
                break;
            }
            self.atualizar_periodicos();
            let agora = Instant::now();
            if acordar_ja || agora >= self.proxima_frame {
                let espera = self.quadro();
                self.proxima_frame = Instant::now() + espera;
            }
            let espera = self.proxima_frame.saturating_duration_since(Instant::now());
            janela::esperar_mensagem(espera.as_millis().min(u32::MAX as u128) as u32);
        }
        self.flyout.fechar();
        self.bandeja.remover();
    }

    fn texturas_em_memoria(&self) -> usize {
        self.instancias.iter().map(InstanciaPet::texturas_ativas).sum()
    }

    fn bytes_atlases_em_memoria(&self) -> usize {
        bytes_atlases_unicos(self.instancias.iter().map(|i| &i.atlas))
    }

    fn resumo_telemetria(&self) -> String {
        formatar_telemetria(
            self.telemetria,
            self.texturas_em_memoria(),
            self.bytes_atlases_em_memoria(),
            self.pausado,
            self.tela_cheia,
            self.cfg.fantasma,
        )
    }

    fn atualizar_tooltip_se_mudou(&mut self, forcar_estado: bool) {
        let tex = self.texturas_em_memoria();
        let bytes = self.bytes_atlases_em_memoria();
        let estado_atual = (self.pausado, self.tela_cheia, self.cfg.fantasma, tex, bytes);
        let estado_mudou = estado_atual != self.ultimo_estado_tooltip;
        let agora = Instant::now();
        if !forcar_estado && !estado_mudou && agora.saturating_duration_since(self.ultima_telemetria_tooltip) < INTERVALO_TOOLTIP_IPC {
            return;
        }
        let novo = self.resumo_telemetria();
        if novo != self.ultimo_tooltip {
            self.bandeja.atualizar_tooltip(&novo);
            self.ultimo_tooltip = novo;
            self.ultima_telemetria_tooltip = agora;
        }
        self.ultimo_estado_tooltip = estado_atual;
    }

    fn comemorar_todos(&mut self, balao: Option<&'static str>) {
        let escala = escala_tela(&self.cfg);
        for inst in &mut self.instancias {
            inst.comemorar(&self.c.pets, escala, balao);
        }
    }

    fn estado_menu(&self) -> EstadoMenu {
        EstadoMenu {
            cantinho: self.cfg.cantinho,
            pausado: self.pausado,
            fantasma: self.cfg.fantasma,
            minimizar_para_bandeja: self.cfg.minimizar_para_bandeja,
            galeria_minimizada: self.galeria_minimizada,
            escala: self.cfg.escala,
            sentar_janela: self.cfg.sentar_janela_ativa,
            modo_foco: self.cfg.modo_foco,
            atalho_comemorar: self.cfg.atalho_comemorar,
            iniciar_com_windows: self.iniciar_com_windows,
            atalho_erro: self.atalho_erro,
            resumo_telemetria: formatar_resumo_menu(self.telemetria),
            ativos: self.instancias.iter().map(|i| PetAtivoMenu { uid: i.uid, nome: i.nome.clone() }).collect(),
            pode_adicionar: self.instancias.len() < config::MAX_PETS,
        }
    }

    fn executar_comando(&mut self, cmd: Comando) -> bool {
        match cmd {
            Comando::Sair => return false,
            Comando::Pausar => {
                self.pausado = !self.pausado;
                self.atualizar_tooltip_se_mudou(true);
            }
            Comando::Cantinho => self.alternar_cantinho(),
            Comando::Galeria => {
                let modo = if self.galeria_minimizada && self.galeria_modo_adicionar {
                    ModoGaleria::Adicionar
                } else {
                    ModoGaleria::Trocar
                };
                self.abrir_galeria(modo);
            }
            Comando::AdicionarPet => self.abrir_galeria(ModoGaleria::Adicionar),
            Comando::RemoverPet(uid) => self.remover_pet(uid),
            Comando::CelebrateAll => self.comemorar_todos(Some("YAY!")),
            Comando::ImportarPacote => self.abrir_galeria(ModoGaleria::Importar),
            Comando::Escala(nova_escala) => self.alterar_escala(nova_escala),
            Comando::SentarJanela => self.alternar_sentar_janela(),
            Comando::ModoFoco => self.alternar_modo_foco(),
            Comando::AtalhoComemorar => self.alternar_atalho(),
            Comando::Fantasma => self.alternar_fantasma(),
            Comando::MinimizarBandeja => self.alternar_minimizar_bandeja(),
            Comando::IniciarComWindows => self.alternar_iniciar_com_windows(),
        }
        true
    }

    fn atualizar_limites_por_display(&mut self) {
        if self.cfg.sentar_janela_ativa {
            let area = sistema::area_trabalho();
            let altura_ref = self.instancias.first().map_or(104, |i| i.atlas.quadro(Anim::Parado, 0).altura as i32);
            self.ultima_borda = self.rastreador.borda_ativa(&area, altura_ref);
        } else {
            self.ultima_borda = None;
        }
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        let cantinho = self.cfg.cantinho;
        for inst in &mut self.instancias {
            let q = inst.atlas.quadro(Anim::Parado, 0);
            let cx = inst.pet.x().round() as i32 + q.largura as i32 / 2;
            let cy = inst.pet.posicao_solta().map(|(_, y)| y.round() as i32).unwrap_or(inst.area_monitor.base - 1);
            inst.atualizar_monitor_por_ponto(cx, cy, borda, cantinho);
        }
    }

    /// Devolve `(continuar, forcar_quadro)`.
    fn tratar_entrada(&mut self) -> (bool, bool) {
        let mut forcar_quadro = false;
        for ev in janela::drenar_eventos() {
            match ev {
                EventoEntrada::ArrastoPet { id, x, y } => {
                    let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
                    let cantinho = self.cfg.cantinho;
                    if let Some(inst) = self.instancias.iter_mut().find(|i| i.uid == id) {
                        let q = inst.atlas.quadro(Anim::Parado, 0);
                        inst.atualizar_monitor_por_ponto(
                            x + q.largura as i32 / 2,
                            y + q.altura as i32 / 2,
                            borda,
                            cantinho,
                        );
                        inst.pet.arrastar(x as f32, y as f32, &inst.lim);
                        forcar_quadro = true;
                    }
                }
                EventoEntrada::SoltouPet(id) => {
                    self.soltar_instancia(id);
                    forcar_quadro = true;
                }
                EventoEntrada::CliquePet(id) => {
                    let escala = escala_tela(&self.cfg);
                    if let Some(inst) = self.instancias.iter_mut().find(|i| i.uid == id) {
                        let pronto = inst.status.mostra_pronto();
                        inst.status.clique();
                        if pronto {
                            inst.comemorar(&self.c.pets, escala, None);
                        } else {
                            inst.pet.reagir(Reacao::Acenar);
                        }
                        forcar_quadro = true;
                    }
                }
                EventoEntrada::DuploCliquePet(id) => {
                    let escala = escala_tela(&self.cfg);
                    if let Some(inst) = self.instancias.iter_mut().find(|i| i.uid == id) {
                        inst.comemorar(&self.c.pets, escala, None);
                        forcar_quadro = true;
                    }
                }
                EventoEntrada::AtalhoComemorar => {
                    if !self.pausado && !self.tela_cheia {
                        self.comemorar_todos(Some("YAY!"));
                        forcar_quadro = true;
                    }
                }
                EventoEntrada::BandejaEsquerdo => {
                    if self.galeria_minimizada {
                        let modo = if self.galeria_modo_adicionar {
                            ModoGaleria::Adicionar
                        } else {
                            ModoGaleria::Trocar
                        };
                        self.abrir_galeria(modo);
                        forcar_quadro = true;
                    } else {
                        self.iniciar_com_windows = sistema::iniciar_com_windows();
                        let estado = self.estado_menu();
                        self.flyout.alternar(&estado);
                    }
                }
                EventoEntrada::BandejaDireito => {
                    self.iniciar_com_windows = sistema::iniciar_com_windows();
                    let estado = self.estado_menu();
                    self.flyout.alternar(&estado);
                }
                EventoEntrada::AbrirUI => {
                    if self.galeria_minimizada {
                        let modo = if self.galeria_modo_adicionar {
                            ModoGaleria::Adicionar
                        } else {
                            ModoGaleria::Trocar
                        };
                        self.abrir_galeria(modo);
                        forcar_quadro = true;
                    } else {
                        self.iniciar_com_windows = sistema::iniciar_com_windows();
                        let estado = self.estado_menu();
                        self.flyout.abrir(&estado);
                    }
                }
                EventoEntrada::ComandoBandeja(cmd) => {
                    if !self.executar_comando(cmd) {
                        return (false, false);
                    }
                    if self.flyout.visivel() {
                        let estado = self.estado_menu();
                        self.flyout.atualizar(&estado);
                    }
                    forcar_quadro = true;
                }
                EventoEntrada::TemaMudou => {
                    self.flyout.recarregar_tema();
                }
                EventoEntrada::DisplayMudou => {
                    self.atualizar_limites_por_display();
                    forcar_quadro = true;
                }
                EventoEntrada::BandejaRecriada => {
                    let _ = self.bandeja.recriar(&self.ultimo_tooltip);
                }
            }
        }
        (true, forcar_quadro)
    }

    fn abrir_galeria(&mut self, mut modo: ModoGaleria) {
        if modo == ModoGaleria::Adicionar && self.instancias.len() >= config::MAX_PETS {
            self.galeria_minimizada = false;
            self.galeria_modo_adicionar = false;
            return;
        }
        loop {
            if modo == ModoGaleria::Adicionar && self.instancias.len() >= config::MAX_PETS {
                modo = ModoGaleria::Trocar;
            }
            let atual = self.instancias.first().map(|i| i.pet_id.clone()).unwrap_or_default();
            let ativos: Vec<String> = self.instancias.iter().map(|i| i.pet_id.clone()).collect();
            let titulo = match modo {
                ModoGaleria::Trocar => {
                    "Select entity — type to search · Enter selects · Esc closes".to_string()
                }
                ModoGaleria::Adicionar => format!(
                    "Add entity ({}/{}) — Enter selects · Esc closes",
                    self.instancias.len() + 1,
                    config::MAX_PETS
                ),
                ModoGaleria::Importar => {
                    "Importar pacote — arraste um .zip ou pasta de pet aqui".to_string()
                }
            };
            let res = galeria::escolher(
                &self.c.pets,
                &self.c.miniaturas,
                &self.c.cache_atlas,
                &atual,
                &ativos,
                &titulo,
                self.cfg.minimizar_para_bandeja,
            );
            self.ultimo = Instant::now();
            self.proxima_frame = self.ultimo;
            match res {
                ResultadoGaleria::Escolhido(id) => {
                    self.galeria_minimizada = false;
                    self.galeria_modo_adicionar = false;
                    if modo == ModoGaleria::Adicionar && self.instancias.len() < config::MAX_PETS {
                        self.adicionar_pet(id);
                    } else {
                        self.trocar_pet(id);
                    }
                    break;
                }
                ResultadoGaleria::RemoverDaParty(slot) => {
                    if let Some(uid) = self.instancias.get(slot).map(|i| i.uid) {
                        self.remover_pet(uid);
                    }
                }
                ResultadoGaleria::AdicionarNaParty => {
                    if self.instancias.len() < config::MAX_PETS {
                        modo = ModoGaleria::Adicionar;
                    }
                }
                ResultadoGaleria::MinimizadoParaBandeja => {
                    self.galeria_minimizada = true;
                    self.galeria_modo_adicionar = modo == ModoGaleria::Adicionar;
                    break;
                }
                ResultadoGaleria::Fechado => {
                    self.galeria_minimizada = false;
                    self.galeria_modo_adicionar = false;
                    break;
                }
            }
        }
    }

    fn sincronizar_pets_config(&mut self) {
        self.cfg.pets_ativos = self.instancias.iter().map(|i| i.pet_id.clone()).collect();
        self.cfg.pet = self.instancias.first().map(|i| i.pet_id.clone());
    }

    fn atualizar_limites_todos(&mut self) {
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        let cantinho = self.cfg.cantinho;
        for inst in &mut self.instancias {
            inst.recalcular_limites(borda, cantinho);
        }
    }

    fn alterar_escala(&mut self, nova_escala: f32) {
        let nova = nova_escala.clamp(0.25, 1.0);
        if (self.cfg.escala - nova).abs() < 0.001 {
            return;
        }
        self.cfg.escala = nova;
        self.salvar_config();

        let escala = escala_tela(&self.cfg);
        if self.cfg.sentar_janela_ativa && !self.instancias.is_empty() {
            let area = self.instancias[0].area_monitor;
            let alt_est = ((atlas::CELULA_A as f32 * escala).round() as i32).max(1);
            self.ultima_borda = self.rastreador.borda_ativa(&area, alt_est);
        }
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        for inst in &mut self.instancias {
            inst.danca = None;
            inst.golpes.clear();
        }
        let mut cache_atlases: Vec<(String, Arc<Atlas>)> = Vec::new();
        for inst in &mut self.instancias {
            let pasta_pet = self.c.pets.join(&inst.pet_id);
            let novo_atlas = match carregar_atlas_compartilhado(
                &mut cache_atlases,
                &self.c.pets,
                &self.c.cache_atlas,
                &inst.pet_id,
                escala,
            ) {
                Ok(a) => a,
                Err(e) => {
                    log::registrar(&e);
                    continue;
                }
            };
            let q = novo_atlas.quadro(Anim::Parado, 0);
            match Janela::criar(inst.uid, q.largura, q.altura) {
                Ok(mut nova_janela) => {
                    nova_janela.definir_fantasma(self.cfg.fantasma);
                    inst.janela = nova_janela;
                }
                Err(e) => {
                    log::registrar(&format!("{}: não recriou janela ao mudar escala: {e}", inst.pet_id));
                    continue;
                }
            }
            let (p, golpes) = perfil(&pasta_pet, escala);
            inst.pet.definir_perfil(p);
            inst.golpes = golpes;
            inst.atlas = novo_atlas;
            inst.recalcular_limites(borda, self.cfg.cantinho);
            inst.ultimo_visual = None;
            inst.ultima_pos = None;
        }
        self.atualizar_tooltip_se_mudou(true);
    }

    fn trocar_pet(&mut self, id: String) {
        let escala = escala_tela(&self.cfg);
        let reutilizado = self.instancias.iter().skip(1).find(|i| i.pet_id == id).map(|i| Arc::clone(&i.atlas));
        if let Some(inst) = self.instancias.first_mut() {
            inst.danca = None;
            inst.golpes.clear();
        }
        let novo = match reutilizado {
            Some(a) => a,
            None => match atlas::carregar_com_cache(&self.c.pets.join(&id), &self.c.cache_atlas, escala) {
                Ok(a) => Arc::new(a),
                Err(e) => return log::registrar(&e),
            },
        };
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        let Some(inst) = self.instancias.first_mut() else { return };
        let (q_novo, q_atual) = (novo.quadro(Anim::Parado, 0), inst.atlas.quadro(Anim::Parado, 0));
        if (q_novo.largura, q_novo.altura) != (q_atual.largura, q_atual.altura) {
            match Janela::criar(inst.uid, q_novo.largura, q_novo.altura) {
                Ok(mut nova_janela) => {
                    nova_janela.definir_fantasma(self.cfg.fantasma);
                    inst.janela = nova_janela;
                }
                Err(e) => return log::registrar(&format!("{id}: não recriou a janela: {e}")),
            }
        }
        inst.atlas = novo;
        let pasta_pet = self.c.pets.join(&id);
        inst.info_danca = especial::info_celebracao(&pasta_pet);
        let (p, golpes) = perfil(&pasta_pet, escala);
        inst.pet.definir_perfil(p);
        inst.pet.definir_modo_foco(self.cfg.modo_foco);
        inst.pet.definir_comemoracao_aleatoria(self.cfg.comemoracao_aleatoria);
        inst.golpes = golpes;
        inst.pet_id = id.clone();
        inst.nome = catalogo::nome(&self.c.pets, &id);
        inst.recalcular_limites(borda, self.cfg.cantinho);
        inst.balao_extra = None;
        inst.ultimo_visual = None;
        inst.ultima_pos = None;
        inst.pet.reagir(Reacao::Acenar);
        self.sincronizar_pets_config();
        self.salvar_config();
        self.atualizar_tooltip_se_mudou(true);
    }

    fn adicionar_pet(&mut self, id: String) {
        if self.instancias.len() >= config::MAX_PETS {
            return;
        }
        let escala = escala_tela(&self.cfg);
        let atlas = match self.instancias.iter().find(|i| i.pet_id == id).map(|i| Arc::clone(&i.atlas)) {
            Some(existente) => existente,
            None => match atlas::carregar_com_cache(&self.c.pets.join(&id), &self.c.cache_atlas, escala) {
                Ok(a) => Arc::new(a),
                Err(e) => return log::registrar(&e),
            },
        };
        let monitor = self.instancias.first().map(|i| MonitorInfo {
            work_area: i.area_monitor,
            dpi: (i.fator_dpi * 96.0).round() as u32,
        }).unwrap_or_else(|| sistema::monitor_da_janela(self.host.hwnd()));
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        let uid = self.proximo_uid;
        self.proximo_uid += 1;
        let idx = self.instancias.len();
        match InstanciaPet::criar(&self.c, &self.cfg, monitor, borda, uid, id, atlas, idx, idx + 1) {
            Ok(mut inst) => {
                inst.pet.reagir(Reacao::Acenar);
                self.instancias.push(inst);
                self.sincronizar_pets_config();
                self.salvar_config();
                self.atualizar_tooltip_se_mudou(true);
            }
            Err(e) => log::registrar(&format!("failed to add entity: {e}")),
        }
    }

    fn remover_pet(&mut self, uid: usize) {
        if self.instancias.len() <= 1 {
            return;
        }
        let antes = self.instancias.len();
        self.instancias.retain(|i| i.uid != uid);
        if self.instancias.len() != antes {
            self.sincronizar_pets_config();
            self.salvar_config();
            self.atualizar_tooltip_se_mudou(true);
        }
    }

    fn alternar_sentar_janela(&mut self) {
        self.cfg.sentar_janela_ativa = !self.cfg.sentar_janela_ativa;
        self.rastreador.definir_ativo(self.cfg.sentar_janela_ativa);
        if self.cfg.sentar_janela_ativa {
            let area = self.instancias.first().map_or_else(sistema::area_trabalho, |i| i.area_monitor);
            let altura_ref = self.instancias.first().map_or(104, |i| i.atlas.quadro(Anim::Parado, 0).altura as i32);
            self.ultima_borda = self.rastreador.borda_ativa(&area, altura_ref);
        } else {
            self.ultima_borda = None;
        }
        self.atualizar_limites_todos();
        self.salvar_config();
    }

    fn alternar_modo_foco(&mut self) {
        self.cfg.modo_foco = !self.cfg.modo_foco;
        for inst in &mut self.instancias {
            inst.pet.definir_modo_foco(self.cfg.modo_foco);
        }
        self.salvar_config();
    }

    fn alternar_atalho(&mut self) {
        self.cfg.atalho_comemorar = !self.cfg.atalho_comemorar;
        self.atalho_erro = self.host.registrar_atalho(self.cfg.atalho_comemorar).err();
        self.salvar_config();
    }

    fn alternar_fantasma(&mut self) {
        self.cfg.fantasma = !self.cfg.fantasma;
        for inst in &mut self.instancias {
            inst.janela.definir_fantasma(self.cfg.fantasma);
        }
        self.salvar_config();
        self.atualizar_tooltip_se_mudou(true);
    }

    fn alternar_minimizar_bandeja(&mut self) {
        self.cfg.minimizar_para_bandeja = !self.cfg.minimizar_para_bandeja;
        if !self.cfg.minimizar_para_bandeja {
            self.galeria_minimizada = false;
            self.galeria_modo_adicionar = false;
        }
        self.salvar_config();
    }

    fn alternar_iniciar_com_windows(&mut self) {
        let novo = !sistema::iniciar_com_windows();
        match sistema::definir_iniciar_com_windows(novo) {
            Ok(()) => self.iniciar_com_windows = novo,
            Err(e) => log::registrar(&format!("não alterou inicialização com Windows: {e}")),
        }
    }

    fn alternar_cantinho(&mut self) {
        self.cfg.cantinho = !self.cfg.cantinho;
        self.atualizar_limites_todos();
        self.salvar_config();
    }

    /// Grudou na barra (ou cai por gravidade leve): recentra a faixa de passeio ali sem forçar `cantinho = true`.
    fn soltar_instancia(&mut self, uid: usize) {
        let Some(pos) = self.instancias.iter().position(|i| i.uid == uid) else { return };
        let usar_grav = self.cfg.gravidade;
        let borda = if self.cfg.sentar_janela_ativa { self.ultima_borda } else { None };
        let cantinho = self.cfg.cantinho;
        let (grudou, x, solta) = {
            let inst = &mut self.instancias[pos];
            inst.pet.definir_gravidade(usar_grav);
            let q = inst.atlas.quadro(Anim::Parado, 0);
            let cx = inst.pet.x().round() as i32 + q.largura as i32 / 2;
            let cy = inst.pet.posicao_solta().map(|(_, y)| y.round() as i32).unwrap_or(inst.area_monitor.base - 1);
            inst.atualizar_monitor_por_ponto(cx, cy, borda, cantinho);
            let grudou = inst.pet.soltar_com_gravidade(&inst.lim, usar_grav);
            let x = inst.pet.x();
            if grudou {
                inst.ancora_x = Some(x);
                inst.recalcular_limites(borda, cantinho);
            }
            (grudou, x, inst.pet.posicao_solta())
        };
        if self.instancias.len() == 1 || pos == 0 {
            aplicar_soltar_na_config(&mut self.cfg, grudou, x, solta);
            self.salvar_config();
        }
    }

    fn salvar_config(&self) {
        if let Err(e) = config::salvar(&self.c.config, &self.cfg) {
            log::registrar(&format!("não salvou a config: {e}"));
        }
    }

    fn verificar_encontro(&mut self, agora: Instant) {
        if self.cfg.modo_foco || self.instancias.len() < 2 {
            return;
        }
        if let Some(ult) = self.ultimo_encontro {
            if agora.saturating_duration_since(ult) < COOLDOWN_ENCONTRO {
                return;
            }
        }
        let mut par = None;
        'busca: for i in 0..self.instancias.len() {
            if !self.instancias[i].pet.na_barra() || self.instancias[i].pet.dancando() {
                continue;
            }
            let xi = self.instancias[i].pet.x();
            let li = self.instancias[i].atlas.quadro(Anim::Parado, 0).largura as f32;
            for j in (i + 1)..self.instancias.len() {
                if !self.instancias[j].pet.na_barra() || self.instancias[j].pet.dancando() {
                    continue;
                }
                let xj = self.instancias[j].pet.x();
                if (xi - xj).abs() <= li * 1.1 {
                    par = Some((i, j));
                    break 'busca;
                }
            }
        }
        if let Some((i, j)) = par {
            self.ultimo_encontro = Some(agora);
            let fala = "HEY!";
            let escala = escala_tela(&self.cfg);
            self.instancias[i].comemorar(&self.c.pets, escala, Some(fala));
            self.instancias[j].comemorar(&self.c.pets, escala, Some(fala));
        }
    }

    fn atualizar_periodicos(&mut self) {
        let agora = Instant::now();
        if !self.pausado && agora - self.t_tela_cheia >= INTERVALO_TELA_CHEIA {
            let nova = sistema::tela_cheia();
            if nova != self.tela_cheia {
                self.tela_cheia = nova;
                self.atualizar_tooltip_se_mudou(true);
            }
            self.t_tela_cheia = agora;
        }
        if agora - self.t_telemetria >= INTERVALO_TELEMETRIA {
            self.telemetria = self.medidor_cpu.ler();
            self.atualizar_tooltip_se_mudou(false);
            if self.flyout.visivel() {
                let estado = self.estado_menu();
                self.flyout.atualizar(&estado);
            }
            self.t_telemetria = agora;
        }
        if self.pausado || self.tela_cheia {
            return;
        }
        if agora - self.t_cursor >= INTERVALO_CURSOR {
            if self.instancias.iter().any(|i| i.atlas.tem_olhar() && i.pet.pode_olhar_cursor()) {
                let cursor = sistema::posicao_cursor();
                for inst in &mut self.instancias {
                    if inst.atlas.tem_olhar() && inst.pet.pode_olhar_cursor() {
                        let q = inst.atlas.quadro(Anim::Parado, 0);
                        inst.pet.atualizar_cursor(cursor, q.largura, q.altura, true);
                    }
                }
            }
            self.t_cursor = agora;
        }
        if self.cfg.sentar_janela_ativa && agora - self.t_janela >= INTERVALO_JANELA {
            let area = self.instancias.first().map_or_else(sistema::area_trabalho, |i| i.area_monitor);
            let altura_ref = self.instancias.first().map_or(104, |i| i.atlas.quadro(Anim::Parado, 0).altura as i32);
            let nova_borda = self.rastreador.borda_ativa(&area, altura_ref);
            if nova_borda != self.ultima_borda {
                self.ultima_borda = nova_borda;
                self.atualizar_limites_todos();
            }
            self.t_janela = agora;
        }
        if agora - self.t_eventos >= INTERVALO_EVENTOS {
            let escala = escala_tela(&self.cfg);
            for r in self.leitor.ler(agora_ms()) {
                for inst in &mut self.instancias {
                    inst.status.evento(r);
                    if r == Reacao::Comemorar {
                        inst.comemorar(&self.c.pets, escala, None);
                    } else {
                        inst.pet.reagir(r);
                    }
                }
            }
            self.t_eventos = agora;
        }
        if agora - self.t_area >= INTERVALO_AREA {
            self.atualizar_limites_por_display();
            self.t_area = agora;
        }
    }

    /// Desenha (ou move/pula via dirty-frame) todos os pets e devolve quanto esperar até o próximo quadro.
    fn quadro(&mut self) -> Duration {
        let agora = Instant::now();
        let dt = (agora - self.ultimo).as_secs_f32().min(DT_MAXIMO_S);
        self.ultimo = agora;
        if self.pausado || self.tela_cheia {
            for inst in &mut self.instancias {
                inst.esconder();
            }
            return ESPERA_OCULTO;
        }
        let escala = escala_tela(&self.cfg);
        let mut espera_ms = ESPERA_MAX_ATIVO_MS;
        let mut algum_olhar = false;
        for inst in &mut self.instancias {
            if inst.atlas.tem_olhar() && inst.pet.pode_olhar_cursor() {
                algum_olhar = true;
            }
            let ms = inst.passo_e_desenhar(dt);
            if inst.pet.consumir_pedido_celebracao() {
                inst.comemorar(&self.c.pets, escala, None);
            }
            espera_ms = espera_ms.min(ms);
        }
        self.verificar_encontro(agora);
        espera_ms = calcular_espera_olhar_ms(espera_ms, algum_olhar);
        if self.cfg.sentar_janela_ativa {
            espera_ms = espera_ms.min(INTERVALO_JANELA.as_millis() as u64);
        }
        Duration::from_millis(espera_ms)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::selo::Selo;

    #[test]
    fn formatar_telemetria_mostra_ram_cpu_texturas_e_estado() {
        let t = Telemetria { ram_mb: 7.42, cpu_pct: 0.14 };
        let mb3_4 = (3.4 * 1024.0 * 1024.0) as usize;
        assert_eq!(
            formatar_telemetria(t, 1, mb3_4, false, false, false),
            "Desktop Pets · 7.4 MB RAM · 0.1% CPU · 1 tex (3.4 MB) · Ativo"
        );
        assert_eq!(
            formatar_telemetria(t, 3, mb3_4, true, false, false),
            "Desktop Pets · 7.4 MB RAM · 0.1% CPU · 3 tex (3.4 MB) · Pausado"
        );
        assert_eq!(
            formatar_telemetria(t, 2, mb3_4, false, true, false),
            "Desktop Pets · 7.4 MB RAM · 0.1% CPU · 2 tex (3.4 MB) · Tela cheia"
        );
        assert_eq!(
            formatar_telemetria(t, 1, mb3_4, false, false, true),
            "Desktop Pets · 7.4 MB RAM · 0.1% CPU · 1 tex (3.4 MB) · Fantasma"
        );
        assert_eq!(formatar_resumo_menu(t), "Desktop Pets · 7.4 MB · 0.1% CPU");
    }

    #[test]
    fn estado_visual_e_chave_de_efeito_detectam_mudancas_e_fumaca() {
        let base = Efeito::default();
        assert!(!fumaca_ativa(&base));
        assert_eq!(chave_efeito(&base), (0, 0, 0, 0, 0, 0));

        let com_aura = Efeito { aura: 0.5, ..base };
        assert!(!fumaca_ativa(&com_aura));
        assert_ne!(chave_efeito(&base), chave_efeito(&com_aura));

        let com_fumaca = Efeito { fumaca: 0.3, ..base };
        assert!(fumaca_ativa(&com_fumaca));

        let v1 = EstadoVisual { anim: Anim::Parado, quadro_id: 100, efeito_chave: chave_efeito(&base), marca: None };
        let v2 = EstadoVisual { anim: Anim::Parado, quadro_id: 100, efeito_chave: chave_efeito(&base), marca: None };
        let v3 = EstadoVisual {
            anim: Anim::Parado,
            quadro_id: 100,
            efeito_chave: chave_efeito(&base),
            marca: marca_chave(Some(Marca::Selo(Selo::Pronto))),
        };
        assert_eq!(v1, v2);
        assert_ne!(v1, v3);
        let v4 = EstadoVisual {
            anim: Anim::Parado,
            quadro_id: 100,
            efeito_chave: chave_efeito(&base),
            marca: marca_chave(Some(Marca::Balao("PING!"))),
        };
        assert_ne!(v3, v4);
    }

    #[test]
    fn contar_texturas_soma_atlas_danca_e_golpes() {
        assert_eq!(contar_texturas(false, false), 1);
        assert_eq!(contar_texturas(true, false), 2);
        assert_eq!(contar_texturas(false, true), 2);
        assert_eq!(contar_texturas(true, true), 3);
    }

    #[test]
    fn limites_para_borda_senta_no_topo_da_janela_e_cai_para_barra() {
        let area = Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 };
        let borda = BordaJanela { esquerda: 200, direita: 1000, topo: 300 };
        let lim_win = limites_para_borda(100, 110, &area, Some(borda), false, None, 1.0);
        assert_eq!(lim_win.chao, 190.0);
        assert_eq!((lim_win.x_min, lim_win.x_max), (200.0, 900.0));

        let lim_bar = limites_para_borda(100, 110, &area, None, false, None, 1.0);
        assert_eq!(lim_bar.chao, 930.0);
        assert_eq!((lim_bar.x_min, lim_bar.x_max), (0.0, 1820.0));
    }

    #[test]
    fn escala_tela_aplica_teto_seguro_para_hidpi_e_xg() {
        assert_eq!(limitar_escala_tela(1.0, 2.0), ESCALA_TELA_MAX);
        assert_eq!(limitar_escala_tela(1.0, 1.5), 1.5);
        assert!((limitar_escala_tela(0.5867, 1.0) - 0.5867).abs() < 0.0001);
        assert_eq!(limitar_escala_tela(0.10, 1.0), 0.25);
    }

    #[test]
    fn espera_olhar_cursor_so_acorda_a_60ms_quando_pet_pode_olhar() {
        let area = Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 };
        let lim = Limites::da_area(&area, 100, 100, false, None);
        let mut pet = Pet::novo(&lim, 1);
        assert!(pet.pode_olhar_cursor());
        assert_eq!(calcular_espera_olhar_ms(500, pet.pode_olhar_cursor()), 60);

        pet.arrastar(300.0, 300.0, &lim);
        assert!(!pet.pode_olhar_cursor());
        assert_eq!(calcular_espera_olhar_ms(500, pet.pode_olhar_cursor()), 500);
    }

    #[test]
    fn soltar_preserva_cantinho_false_e_atualiza_ancora_ou_solto() {
        let mut cfg = config::Config { cantinho: false, gravidade: true, ..config::Config::default() };
        aplicar_soltar_na_config(&mut cfg, true, 640.0, None);
        assert!(!cfg.cantinho, "soltar não deve forçar cantinho = true");
        assert_eq!(cfg.ancora_x, Some(640.0));
        assert_eq!(cfg.solto, None);

        aplicar_soltar_na_config(&mut cfg, false, 700.0, Some((700.0, 420.0)));
        assert!(!cfg.cantinho);
        assert_eq!(cfg.solto, Some((700.0, 420.0)));
    }

    #[test]
    fn arc_atlas_compartilhado_nao_duplica_contagem_de_bytes() {
        let img = image::RgbaImage::new(atlas::CELULA_L * 8, atlas::CELULA_A * 9);
        let a1 = Arc::new(Atlas::de_imagem(&img, 0.5).unwrap());
        let a2 = Arc::clone(&a1);
        let unico = a1.bytes_em_memoria();
        assert!(unico > 0);
        assert_eq!(bytes_atlases_unicos([&a1, &a2]), unico);

        let a3 = Arc::new(Atlas::de_imagem(&img, 0.5).unwrap());
        assert_eq!(bytes_atlases_unicos([&a1, &a2, &a3]), unico * 2);
    }

    #[test]
    fn borda_no_monitor_filtra_janela_de_outro_monitor() {
        let mon1 = Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 };
        let mon2 = Area { esquerda: 1920, topo: 0, direita: 3840, base: 1040 };
        let janela_mon2 = Some(BordaJanela { esquerda: 2000, direita: 3000, topo: 200 });
        assert_eq!(borda_no_monitor(janela_mon2, &mon1), None);
        assert_eq!(borda_no_monitor(janela_mon2, &mon2), janela_mon2);
    }

    #[test]
    fn resolver_fala_respeita_prioridade_e_preserva_frase_do_pet() {
        assert_eq!(
            resolver_fala_celebracao(Some("YAY!"), Some("BOOP!".into()), Some("HELLO ENGINE!")).as_deref(),
            Some("YAY!")
        );
        assert_eq!(
            resolver_fala_celebracao(None, Some("  SPARK!  ".into()), Some("IGNORED")).as_deref(),
            Some("SPARK!")
        );
        assert_eq!(
            resolver_fala_celebracao(None, None, Some("PING!")).as_deref(),
            Some("PING!")
        );
        assert_eq!(
            resolver_fala_celebracao(None, None, Some("HELLO BOT.")).as_deref(),
            Some("HELLO BOT.")
        );
        assert_eq!(
            resolver_fala_celebracao(None, Some("   ".into()), Some("BEEP!")).as_deref(),
            Some("BEEP!")
        );
        assert_eq!(resolver_fala_celebracao(None, None, None), None);
        assert_eq!(
            resolver_fala_celebracao(None, None, Some("ESTA FRASE TEM MAIS DE VINTE E DOIS CHARS")).as_deref(),
            Some("ESTA FRASE TEM MAIS DE")
        );
    }

    #[test]
    fn demo_mascots_load_validate_and_animate_end_to_end() {
        let demo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets").join("demo");
        let itens = catalogo::listar(&demo_root);
        assert_eq!(itens.len(), 2);
        let lim = Limites::da_area(&Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 }, 96, 104, true, None);

        for (id, expected_cat, expected_style, expected_line) in [
            ("demo-bot", catalogo::Categoria::Robots, gesto::Estilo::Andar, "BOOP!"),
            ("demo-orb", catalogo::Categoria::Geometric, gesto::Estilo::Voar, "PING!"),
        ] {
            let item = itens.iter().find(|i| i.id == id).expect("demo item listed");
            assert_eq!(item.categoria, expected_cat);
            assert!(item.danca, "{id} must expose celebration sheet");

            let dir = demo_root.join(id);
            let rel = crate::validar::validar_pasta(&dir);
            assert!(rel.valido, "{id} errors: {:?}", rel.erros);
            assert_eq!(rel.versao, Some(2));
            assert!(rel.avisos.is_empty(), "{id} warnings: {:?}", rel.avisos);

            let atlas = atlas::carregar(&dir, 0.5).expect("load v2 atlas");
            assert!(atlas.tem_olhar(), "{id} must include 16 look poses");
            assert_eq!(atlas.quadro_olhar(0).unwrap().largura, 96);
            assert_eq!(atlas.quadro_olhar(15).unwrap().altura, 104);

            let perfil = gesto::ler_perfil(&dir).expect("load behaviorProfile");
            assert_eq!(perfil.estilo, expected_style);
            assert_eq!(perfil.fala.as_deref(), Some(expected_line));

            let mut cel_info = especial::info_celebracao(&dir).expect("load celebration info");
            let cel_frames = especial::carregar_danca_resolvendo(&dir, &mut cel_info, 0.5).expect("load celebration frames");
            assert_eq!(cel_frames.len(), 8);
            assert_eq!(especial::fala_celebracao(&dir).as_deref(), Some(expected_line));

            let mut pet = Pet::novo(&lim, 42);
            pet.definir_perfil(perfil);
            let p0 = pet.passo(0.0, &lim);
            assert_eq!(p0.anim, Anim::Parado);
            pet.reagir(Reacao::Acenar);
            let pw = pet.passo(0.1, &lim);
            assert_eq!(pw.anim, Anim::Acenar);
            pet.dancar(cel_info.duracao_s(), cel_info.fps);
            let pc = pet.passo(0.2, &lim);
            assert_eq!(pc.anim, Anim::Dancar);
            assert!(pc.quadro < cel_frames.len());
        }
    }
}
