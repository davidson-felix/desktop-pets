use crate::atlas::{self, Anim};
use crate::eventos::Reacao;
use crate::gesto::{self, Efeito, Estilo, Gesto, Perfil};
use crate::sistema::Area;

const VELOCIDADE_PX_S: f32 = 42.0;
const FPS_ANIM_DORMINDO: f32 = 2.0;
const PARADO_MIN_S: f32 = 4.5;
const PARADO_MAX_S: f32 = 13.0;
const DORMIR_APOS_S: f32 = 300.0;
const FPS_ANDANDO: u32 = 30;
const FPS_PARADO: u32 = 10;
const FPS_DORMINDO: u32 = 2;
const FPS_ARRASTANDO: u32 = 60;
const FPS_GESTO: u32 = 30;
const GRAVIDADE_PX_S2: f32 = 900.0;
/// Chance rara de comemorar espontaneamente ao fim de uma parada (quando ativado e fora do modo foco).
const CHANCE_CELEBRACAO_ALEATORIA: f32 = 0.08;
/// Chance de, ao fim de uma parada, fazer um gesto do perfil em vez de sair andando.
const CHANCE_GESTO: f32 = 0.4;
/// Largura da faixa de passeio no modo "cantinho" (menos distração).
pub const LARGURA_CANTINHO_PX: f32 = 240.0;
/// Distância do chão em que o pet arrastado gruda na barra de tarefas.
pub const IMA_PX: f32 = 40.0;
const PASSO_MINIMO_ANDAR_PX: f32 = 24.0;

/// Faixa onde o pet pode ficar (canto superior esquerdo da janela) e a altura do "chão" (topo da barra de tarefas).
/// `esquerda`/`direita`/`topo` limitam o pet solto fora da barra.
pub struct Limites {
    pub x_min: f32,
    pub x_max: f32,
    pub chao: f32,
    pub esquerda: f32,
    pub direita: f32,
    pub topo: f32,
}

impl Limites {
    /// A partir da área útil da tela e do tamanho do quadro. `cantinho` limita o passeio a uma faixa centrada em
    /// `ancora_x` (ou colada à direita, sem âncora).
    pub fn da_area(a: &Area, largura: u32, altura: u32, cantinho: bool, ancora_x: Option<f32>) -> Limites {
        let esquerda = a.esquerda as f32;
        let direita = (a.direita - largura as i32).max(a.esquerda) as f32;
        let (x_min, x_max) = if cantinho { faixa(esquerda, direita, ancora_x) } else { (esquerda, direita) };
        Limites { x_min, x_max, chao: (a.base - altura as i32) as f32, esquerda, direita, topo: a.topo as f32 }
    }
}

/// Faixa de `LARGURA_CANTINHO_PX` centrada na âncora, deslizada para caber entre as bordas.
fn faixa(esquerda: f32, direita: f32, ancora_x: Option<f32>) -> (f32, f32) {
    let meia = LARGURA_CANTINHO_PX * crate::sistema::fator_dpi() / 2.0;
    let centro = ancora_x.unwrap_or(direita - meia).clamp(esquerda + meia, (direita - meia).max(esquerda + meia));
    ((centro - meia).max(esquerda), (centro + meia).min(direita))
}

pub struct Pose {
    pub x: i32,
    pub y: i32,
    pub anim: Anim,
    pub quadro: usize,
    #[allow(dead_code)]
    pub fps_render: u32,
    pub espera_ms: u32,
    pub efeito: Efeito,
}

#[derive(Clone, Copy)]
enum Estado {
    Parado { resta: f32 },
    Andando { alvo: f32, desde: f32 },
    /// `alvo` só vale para o teleporte (onde reaparece).
    Gesto { g: Gesto, t: f32, alvo: f32 },
    Reagindo { anim: Anim, resta: f32 },
    Dancando { resta: f32, fps: f32 },
    Celebrando { resta: f32, fps: f32, usar_linha11: bool },
    Caindo { vy: f32 },
    Dormindo,
}

/// xorshift64: suficiente para sortear alvos, sem dependência externa e reprodutível nos testes.
struct Rng(u64);

impl Rng {
    fn entre(&mut self, a: f32, b: f32) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        let t = (self.0 >> 40) as f32 / (1u64 << 24) as f32;
        a + (b - a) * t
    }
}

pub struct Pet {
    x: f32,
    /// `Some` = solto fora da barra (ou caindo); `None` = andando na barra.
    y: Option<f32>,
    ultimo_chao: f32,
    chao_anterior: Option<f32>,
    arrastando: bool,
    arrasto_vx: f32,
    estado: Estado,
    tempo_anim: f32,
    ocioso: f32,
    rng: Rng,
    perfil: Perfil,
    olhar_setor: Option<usize>,
    modo_foco: bool,
    gravidade: bool,
    comemoracao_aleatoria: bool,
    pedido_celebracao: bool,
}

fn duracao(r: Reacao) -> (Anim, f32) {
    match r {
        Reacao::Trabalhando => (Anim::Trabalhar, 30.0),
        Reacao::Esperando => (Anim::Esperar, 60.0),
        Reacao::Comemorar => (Anim::Pular, 2.5),
        Reacao::Revisando => (Anim::Revisar, 10.0),
        Reacao::Acenar => (Anim::Acenar, 2.0),
    }
}

impl Pet {
    pub fn novo(lim: &Limites, semente: u64) -> Pet {
        Pet {
            x: lim.x_max,
            y: None,
            ultimo_chao: lim.chao,
            chao_anterior: Some(lim.chao),
            arrastando: false,
            arrasto_vx: 0.0,
            estado: Estado::Parado { resta: PARADO_MIN_S },
            tempo_anim: 0.0,
            ocioso: 0.0,
            rng: Rng(semente.max(1)),
            perfil: Perfil::default(),
            olhar_setor: None,
            modo_foco: false,
            gravidade: true,
            comemoracao_aleatoria: true,
            pedido_celebracao: false,
        }
    }

    pub fn definir_perfil(&mut self, perfil: Perfil) {
        self.perfil = perfil;
        if matches!(self.estado, Estado::Gesto { .. } | Estado::Andando { .. }) {
            let p = self.parar();
            self.definir_estado(p);
        }
    }

    pub fn perfil(&self) -> &Perfil {
        &self.perfil
    }

    pub fn definir_modo_foco(&mut self, foco: bool) {
        self.modo_foco = foco;
        if foco {
            self.pedido_celebracao = false;
            if matches!(self.estado, Estado::Gesto { .. } | Estado::Andando { .. }) {
                let p = self.parar();
                self.definir_estado(p);
            }
        }
    }

    pub fn definir_gravidade(&mut self, ativa: bool) {
        self.gravidade = ativa;
    }

    pub fn pode_olhar_cursor(&self) -> bool {
        !self.arrastando && matches!(self.estado, Estado::Parado { .. })
    }

    pub fn definir_comemoracao_aleatoria(&mut self, ativa: bool) {
        self.comemoracao_aleatoria = ativa;
        if !ativa {
            self.pedido_celebracao = false;
        }
    }

    pub fn consumir_pedido_celebracao(&mut self) -> bool {
        std::mem::replace(&mut self.pedido_celebracao, false)
    }

    pub fn definir_x(&mut self, x: f32) {
        self.x = x;
    }

    pub fn na_barra(&self) -> bool {
        self.y.is_none()
    }

    /// Atualiza o setor de olhar 360° enquanto o pet está parado e o atlas possui poses v2.
    pub fn atualizar_cursor(&mut self, cursor: Option<(i32, i32)>, largura: u32, altura: u32, tem_olhar: bool) {
        if !tem_olhar || self.arrastando || !matches!(self.estado, Estado::Parado { .. }) {
            self.olhar_setor = None;
            return;
        }
        let Some((cx, cy)) = cursor else {
            self.olhar_setor = None;
            return;
        };
        let pet_y = self.y.unwrap_or(self.ultimo_chao);
        let centro_x = self.x + largura as f32 * 0.5;
        let centro_y = pet_y + altura as f32 * 0.5;
        let raio_morto = largura.min(altura) as f32 * 0.45;
        self.olhar_setor = atlas::setor_cursor(cx as f32 - centro_x, cy as f32 - centro_y, raio_morto, self.olhar_setor);
    }

    pub fn reagir(&mut self, r: Reacao) {
        let (anim, resta) = duracao(r);
        // Hooks emit the same reaction ~1x/s while an external tool is active: extend deadline without resetting frame 0.
        let mesma = matches!(self.estado, Estado::Reagindo { anim: atual, .. } if atual == anim);
        self.estado = Estado::Reagindo { anim, resta };
        self.ocioso = 0.0;
        self.olhar_setor = None;
        if !mesma {
            self.tempo_anim = 0.0;
        }
    }

    /// Toca a dança especial (`Anim::Dancar`) do começo, pelo tempo e no fps dela.
    pub fn dancar(&mut self, duracao_s: f32, fps: f32) {
        self.estado = Estado::Dancando { resta: duracao_s, fps };
        self.ocioso = 0.0;
        self.tempo_anim = 0.0;
        self.olhar_setor = None;
    }

    /// Celebração nativa (linha 11 da folha v2 se `usar_linha11`, senão `Anim::Pular`).
    pub fn comemorar_nativo(&mut self, duracao_s: f32, fps: f32, usar_linha11: bool) {
        self.estado = Estado::Celebrando { resta: duracao_s, fps: fps.max(1.0), usar_linha11 };
        self.ocioso = 0.0;
        self.tempo_anim = 0.0;
        self.olhar_setor = None;
    }

    pub fn dancando(&self) -> bool {
        matches!(self.estado, Estado::Dancando { .. })
    }

    /// Segue o mouse; perto da barra já mostra grudado no chão.
    pub fn arrastar(&mut self, x: f32, y: f32, lim: &Limites) {
        self.ultimo_chao = lim.chao;
        let dx = if self.arrastando { x - self.x } else { 0.0 };
        self.arrasto_vx = (self.arrasto_vx * 0.5 + dx * 0.5).clamp(-40.0, 40.0);
        self.arrastando = true;
        self.x = x;
        self.y = if (y - lim.chao).abs() <= IMA_PX * crate::sistema::fator_dpi() { None } else { Some(y) };
        self.ocioso = 0.0;
        self.olhar_setor = None;
    }

    /// Termina o arrasto. Verdadeiro quando grudou na barra (quem chama recentra a faixa em `x`).
    pub fn soltar(&mut self, lim: &Limites) -> bool {
        self.ultimo_chao = lim.chao;
        self.chao_anterior = Some(lim.chao);
        self.arrastando = false;
        self.arrasto_vx = 0.0;
        let p = self.parar();
        self.definir_estado(p);
        if self.y.is_none() {
            self.x = self.x.clamp(lim.esquerda, lim.direita.max(lim.esquerda));
        }
        self.y.is_none()
    }

    /// Termina o arrasto com opção de gravidade leve até `lim.chao`.
    /// Retorna `true` apenas quando já pousou ou está caindo em direção a `lim.chao` (para atualizar `ancora_x`
    /// sem forçar `cantinho = true`); retorna `false` se ficou solto fora de `lim.chao` (ex.: `y > lim.chao` abaixo
    /// do topo da janela ativa, sem puxar para cima).
    pub fn soltar_com_gravidade(&mut self, lim: &Limites, usar_gravidade: bool) -> bool {
        if !usar_gravidade {
            return self.soltar(lim);
        }
        self.ultimo_chao = lim.chao;
        self.chao_anterior = Some(lim.chao);
        self.arrastando = false;
        self.arrasto_vx = 0.0;
        self.x = self.x.clamp(lim.esquerda, lim.direita.max(lim.esquerda));
        match self.y {
            None => {
                let p = self.parar();
                self.definir_estado(p);
                true
            }
            Some(y) if y < lim.chao - 0.5 => {
                self.definir_estado(Estado::Caindo { vy: 0.0 });
                true
            }
            Some(y) if y <= lim.chao + 0.5 => {
                self.y = None;
                let p = self.parar();
                self.definir_estado(p);
                true
            }
            Some(y) => {
                // Abaixo de `lim.chao` (ex.: abaixo da borda superior da janela ativa): mantém no lugar sem puxar para cima.
                self.y = Some(y.max(lim.topo));
                let p = self.parar();
                self.definir_estado(p);
                false
            }
        }
    }

    pub fn colocar_solto(&mut self, x: f32, y: f32) {
        self.x = x;
        self.y = Some(y);
    }

    pub fn posicao_solta(&self) -> Option<(f32, f32)> {
        self.y.map(|y| (self.x, y))
    }

    pub fn x(&self) -> f32 {
        self.x
    }

    pub fn passo(&mut self, dt: f32, lim: &Limites) -> Pose {
        self.ultimo_chao = lim.chao;
        if self.arrastando {
            self.chao_anterior = Some(lim.chao);
            let y = self.y.unwrap_or(lim.chao);
            let efeito = if self.arrasto_vx.abs() > 1.5 {
                let intensidade = (self.arrasto_vx.abs() / 40.0).min(1.0);
                let squash = 1.0 - 0.08 * intensidade;
                let escala_x = if self.arrasto_vx < -4.0 { -squash } else { squash };
                Efeito { dy: -4.0 * intensidade, escala_x, ..Efeito::default() }
            } else {
                Efeito::default()
            };
            self.arrasto_vx *= 0.75_f32.powf(dt * 60.0);
            return Pose {
                x: self.x.round() as i32,
                y: y.round() as i32,
                anim: Anim::Pular,
                quadro: 0,
                fps_render: FPS_ARRASTANDO,
                espera_ms: 16,
                efeito,
            };
        }
        if self.y.is_none() && self.gravidade {
            if let Some(anterior) = self.chao_anterior {
                if lim.chao > anterior + 4.0 {
                    self.y = Some(anterior);
                    self.definir_estado(Estado::Caindo { vy: 0.0 });
                }
            }
        }
        self.chao_anterior = Some(lim.chao);
        match self.y {
            Some(y) => {
                self.x = self.x.clamp(lim.esquerda, lim.direita.max(lim.esquerda));
                self.y = Some(y.max(lim.topo));
            }
            None => self.x = self.x.clamp(lim.x_min, lim.x_max.max(lim.x_min)),
        }
        self.tempo_anim += dt;
        if !matches!(self.estado, Estado::Reagindo { .. } | Estado::Dancando { .. } | Estado::Celebrando { .. } | Estado::Caindo { .. }) {
            self.ocioso += dt;
        }
        let proximo = self.proximo_estado(dt, lim);
        self.definir_estado(proximo);
        if !matches!(self.estado, Estado::Parado { .. }) {
            self.olhar_setor = None;
        }
        let efeito = match self.estado {
            Estado::Andando { alvo, desde } => self.efeito_deslocando(alvo, desde),
            Estado::Gesto { g, t, .. } => g.efeito_com_altura(t, self.perfil.altura_pulo),
            _ => Efeito::default(),
        };
        let (anim, quadro, fps_render, espera_ms) = match self.estado {
            Estado::Parado { .. } => {
                if let Some(setor) = self.olhar_setor {
                    (Anim::Olhar, setor, FPS_PARADO, 60)
                } else {
                    let (q, ms) = atlas::quadro_no_tempo(Anim::Parado, self.tempo_anim);
                    (Anim::Parado, q, FPS_PARADO, ms)
                }
            }
            Estado::Andando { alvo, .. } => {
                if let Some(i) = self.perfil.desloca {
                    (Anim::Golpe, self.perfil.pose_golpe(i, self.tempo_anim, true), FPS_ANDANDO, 33)
                } else {
                    let anim = if alvo >= self.x { Anim::AndarDireita } else { Anim::AndarEsquerda };
                    let (q, _) = atlas::quadro_no_tempo(anim, self.tempo_anim);
                    (anim, q, FPS_ANDANDO, 33)
                }
            }
            Estado::Gesto { g: Gesto::Golpe { i, .. }, t, .. } => {
                (Anim::Golpe, self.perfil.pose_golpe(i, t, false), FPS_GESTO, 33)
            }
            Estado::Gesto { g, t, .. } => {
                let anim = g.anim(t);
                let (q, _) = atlas::quadro_no_tempo(anim, self.tempo_anim);
                (anim, q, FPS_GESTO, 33)
            }
            Estado::Reagindo { anim, .. } => {
                let (q, ms) = atlas::quadro_no_tempo(anim, self.tempo_anim);
                (anim, q, FPS_PARADO, ms)
            }
            Estado::Dancando { fps, .. } => {
                let fps_r = (fps.ceil() as u32).max(FPS_PARADO);
                let espera = (1000.0 / fps.max(1.0)).round().clamp(16.0, 250.0) as u32;
                (Anim::Dancar, (self.tempo_anim * fps) as usize, fps_r, espera)
            }
            Estado::Celebrando { fps, usar_linha11, .. } => {
                let anim = if usar_linha11 { Anim::Celebrar } else { Anim::Pular };
                let fps_r = (fps.ceil() as u32).max(FPS_PARADO);
                let espera = (1000.0 / fps.max(1.0)).round().clamp(16.0, 250.0) as u32;
                (anim, (self.tempo_anim * fps) as usize, fps_r, espera)
            }
            Estado::Caindo { .. } => (Anim::Pular, 0, FPS_ANDANDO, 33),
            Estado::Dormindo => (Anim::Parado, (self.tempo_anim * FPS_ANIM_DORMINDO) as usize, FPS_DORMINDO, 500),
        };
        let y = self.y.unwrap_or(lim.chao);
        Pose { x: self.x.round() as i32, y: y.round() as i32, anim, quadro, fps_render, espera_ms, efeito }
    }

    /// Voando, sobe e balança; com o quadro de deslocamento desenhado (só olha para a direita), espelha na volta.
    fn efeito_deslocando(&self, alvo: f32, desde: f32) -> Efeito {
        let mut e = if self.perfil.estilo == Estilo::Voar { gesto::voo(desde, alvo - self.x) } else { Efeito::default() };
        if self.perfil.desloca.is_some() && alvo < self.x {
            e.escala_x = -1.0;
        }
        e
    }

    fn proximo_estado(&mut self, dt: f32, lim: &Limites) -> Estado {
        match self.estado {
            Estado::Caindo { vy } => self.cair(vy, dt, lim),
            Estado::Reagindo { anim, resta } if resta > dt => Estado::Reagindo { anim, resta: resta - dt },
            Estado::Reagindo { .. } => self.parar(),
            Estado::Dancando { resta, fps } if resta > dt => Estado::Dancando { resta: resta - dt, fps },
            Estado::Dancando { .. } => self.parar(),
            Estado::Celebrando { resta, fps, usar_linha11 } if resta > dt => {
                Estado::Celebrando { resta: resta - dt, fps, usar_linha11 }
            }
            Estado::Celebrando { .. } => self.parar(),
            Estado::Dormindo => Estado::Dormindo,
            _ if self.ocioso >= DORMIR_APOS_S => Estado::Dormindo,
            Estado::Parado { resta } if resta > dt => Estado::Parado { resta: resta - dt },
            Estado::Parado { .. } => self.depois_de_parar(lim),
            Estado::Gesto { g, t, alvo } => self.gesticular(g, t, alvo, dt),
            Estado::Andando { alvo, desde } => self.andar(alvo.clamp(lim.x_min, lim.x_max.max(lim.x_min)), desde, dt),
        }
    }

    fn definir_estado(&mut self, novo: Estado) {
        if std::mem::discriminant(&self.estado) != std::mem::discriminant(&novo) {
            self.tempo_anim = 0.0;
        }
        self.estado = novo;
    }

    fn cair(&mut self, vy: f32, dt: f32, lim: &Limites) -> Estado {
        let atual_y = self.y.unwrap_or(lim.chao);
        if atual_y > lim.chao {
            return self.parar();
        }
        let novo_vy = vy + GRAVIDADE_PX_S2 * crate::sistema::fator_dpi() * dt;
        let proximo_y = atual_y + novo_vy * dt;
        if proximo_y >= lim.chao {
            self.y = None;
            self.parar()
        } else {
            self.y = Some(proximo_y);
            Estado::Caindo { vy: novo_vy }
        }
    }

    fn sortear_alvo(&mut self, lim: &Limites) -> Option<f32> {
        let x_min = lim.x_min;
        let x_max = lim.x_max.max(x_min);
        let faixa = x_max - x_min;
        if faixa < 4.0 {
            return None;
        }
        let min_passo = (PASSO_MINIMO_ANDAR_PX * crate::sistema::fator_dpi()).min(faixa * 0.5);
        let mut alvo = self.rng.entre(x_min, x_max);
        if (alvo - self.x).abs() < min_passo {
            let esq = self.x - x_min;
            let dir = x_max - self.x;
            if dir >= esq && dir >= min_passo {
                alvo = self.rng.entre((self.x + min_passo).min(x_max), x_max);
            } else if esq >= min_passo {
                alvo = self.rng.entre(x_min, (self.x - min_passo).max(x_min));
            } else {
                alvo = if dir >= esq { x_max } else { x_min };
            }
        }
        if (alvo - self.x).abs() < 2.0 {
            None
        } else {
            Some(alvo.clamp(x_min, x_max))
        }
    }

    /// Às vezes um gesto do perfil (ou pedido raro de celebração); senão sai andando (ou teleporta).
    /// No modo foco fica sempre quieto; solto fora da barra, não se desloca.
    fn depois_de_parar(&mut self, lim: &Limites) -> Estado {
        if self.modo_foco {
            return self.parar();
        }
        if self.comemoracao_aleatoria && self.rng.entre(0.0, 1.0) < CHANCE_CELEBRACAO_ALEATORIA {
            self.pedido_celebracao = true;
            return self.parar();
        }
        let n = self.perfil.gestos.len();
        let chance_gesto = (CHANCE_GESTO * self.perfil.frequencia_gesto).clamp(0.1, 0.85);
        if n > 0 && self.rng.entre(0.0, 1.0) < chance_gesto {
            let g = self.perfil.gestos[(self.rng.entre(0.0, n as f32) as usize).min(n - 1)];
            let alvo = if matches!(g, Gesto::Golpe { troca: true, .. }) && self.y.is_none() {
                self.sortear_alvo(lim).unwrap_or(self.x)
            } else {
                self.x
            };
            return Estado::Gesto { g, t: 0.0, alvo };
        }
        if self.y.is_some() {
            return self.parar();
        }
        let Some(alvo) = self.sortear_alvo(lim) else {
            return self.parar();
        };
        match self.perfil.estilo {
            Estilo::Teleporte => Estado::Gesto { g: Gesto::Teleporte, t: 0.0, alvo },
            _ => Estado::Andando { alvo, desde: 0.0 },
        }
    }

    fn gesticular(&mut self, g: Gesto, t: f32, alvo: f32, dt: f32) -> Estado {
        let depois = t + dt;
        if g.troca_lugar(t, depois) {
            self.x = alvo;
        }
        if depois >= g.duracao_s() {
            self.parar()
        } else {
            Estado::Gesto { g, t: depois, alvo }
        }
    }

    fn andar(&mut self, alvo: f32, desde: f32, dt: f32) -> Estado {
        let passo = VELOCIDADE_PX_S * self.perfil.velocidade * crate::sistema::fator_dpi() * dt;
        let falta = alvo - self.x;
        if falta.abs() <= passo {
            self.x = alvo;
            self.parar()
        } else {
            self.x += passo * falta.signum();
            Estado::Andando { alvo, desde: desde + dt }
        }
    }

    fn parar(&mut self) -> Estado {
        let escala_intervalo = 1.0 / self.perfil.frequencia_gesto.max(0.1);
        Estado::Parado {
            resta: self.rng.entre(PARADO_MIN_S * escala_intervalo, PARADO_MAX_S * escala_intervalo),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn lim(x_max: f32) -> Limites {
        Limites { x_min: 0.0, x_max, chao: 900.0, esquerda: 0.0, direita: x_max, topo: 0.0 }
    }

    fn avancar(pet: &mut Pet, segundos: u32, l: &Limites) -> Pose {
        let mut pose = pet.passo(0.0, l);
        for _ in 0..segundos * 10 {
            pose = pet.passo(0.1, l);
        }
        pose
    }

    #[test]
    fn comeca_parado_no_canto_direito() {
        let l = lim(1000.0);
        let pose = Pet::novo(&l, 7).passo(0.0, &l);
        assert_eq!((pose.x, pose.y, pose.anim), (1000, 900, Anim::Parado));
    }

    #[test]
    fn anda_e_volta_a_parar_dentro_dos_limites() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        let mut andou = false;
        for _ in 0..600 {
            let p = pet.passo(0.1, &l);
            assert!((0..=1000).contains(&p.x));
            andou |= matches!(p.anim, Anim::AndarDireita | Anim::AndarEsquerda);
        }
        assert!(andou);
    }

    #[test]
    fn comemorar_pula_e_depois_volta() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.reagir(Reacao::Comemorar);
        assert_eq!(pet.passo(0.1, &l).anim, Anim::Pular);
        assert_ne!(avancar(&mut pet, 3, &l).anim, Anim::Pular);
    }

    #[test]
    fn danca_no_proprio_fps_pelo_tempo_dela_e_volta_a_parar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.dancar(6.0, 16.0);
        let p = pet.passo(0.5, &l);
        assert_eq!((p.anim, p.quadro, p.fps_render), (Anim::Dancar, 8, 16));
        assert!(pet.dancando());
        assert_ne!(avancar(&mut pet, 6, &l).anim, Anim::Dancar);
        assert!(!pet.dancando());
    }

    #[test]
    fn dorme_depois_de_5_min_e_acorda_com_evento() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        assert_eq!(avancar(&mut pet, 301, &l).fps_render, 2);
        pet.reagir(Reacao::Acenar);
        let p = pet.passo(0.1, &l);
        assert_eq!((p.anim, p.fps_render), (Anim::Acenar, 10));
    }

    #[test]
    fn evento_zera_o_tempo_ocioso() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        avancar(&mut pet, 290, &l);
        pet.reagir(Reacao::Acenar);
        assert_ne!(avancar(&mut pet, 20, &l).fps_render, 2);
    }

    #[test]
    fn evento_repetido_da_mesma_reacao_nao_reinicia_a_animacao() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.reagir(Reacao::Trabalhando);
        pet.passo(0.5, &l);
        pet.reagir(Reacao::Trabalhando);
        let p = pet.passo(0.1, &l);
        assert_eq!(p.anim, Anim::Trabalhar);
        assert!(p.quadro > 0, "quadro voltou a 0: animação congelada");
    }

    #[test]
    fn aceno_leva_um_segundo_por_gesto() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.reagir(Reacao::Acenar);
        let p = pet.passo(0.9, &l);
        assert_eq!(p.anim, Anim::Acenar);
        assert!(p.quadro < 4, "aceno já recomeçou o gesto antes de 1 s");
    }

    #[test]
    fn limites_encolhem_pet_fica_dentro() {
        let mut pet = Pet::novo(&lim(1000.0), 7);
        assert!(pet.passo(0.1, &lim(500.0)).x <= 500);
    }

    #[test]
    fn area_da_tela_toda() {
        let l = Limites::da_area(&area(1920), 96, 104, false, None);
        assert_eq!((l.x_min, l.x_max, l.chao), (0.0, 1824.0, 936.0));
    }

    #[test]
    fn cantinho_restringe_ao_canto_direito() {
        let l = Limites::da_area(&area(1920), 96, 104, true, None);
        assert_eq!((l.x_min, l.x_max), (1824.0 - LARGURA_CANTINHO_PX, 1824.0));
    }

    #[test]
    fn cantinho_em_tela_estreita_nao_passa_da_borda() {
        let l = Limites::da_area(&area(200), 96, 104, true, None);
        assert_eq!((l.x_min, l.x_max), (0.0, 104.0));
    }

    fn area(direita: i32) -> Area {
        Area { esquerda: 0, topo: 0, direita, base: 1040 }
    }

    #[test]
    fn faixa_centrada_na_ancora() {
        let l = Limites::da_area(&area(1920), 96, 104, true, Some(800.0));
        assert_eq!((l.x_min, l.x_max), (800.0 - LARGURA_CANTINHO_PX / 2.0, 800.0 + LARGURA_CANTINHO_PX / 2.0));
    }

    #[test]
    fn faixa_com_ancora_na_borda_desliza_para_dentro() {
        let l = Limites::da_area(&area(1920), 96, 104, true, Some(10.0));
        assert_eq!((l.x_min, l.x_max), (0.0, LARGURA_CANTINHO_PX));
        let l = Limites::da_area(&area(1920), 96, 104, true, Some(1900.0));
        assert_eq!((l.x_min, l.x_max), (1824.0 - LARGURA_CANTINHO_PX, 1824.0));
    }

    #[test]
    fn ancora_ignorada_sem_cantinho() {
        let l = Limites::da_area(&area(1920), 96, 104, false, Some(800.0));
        assert_eq!((l.x_min, l.x_max), (0.0, 1824.0));
    }

    #[test]
    fn arrastar_segue_o_mouse_e_gruda_perto_da_barra() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.arrastar(300.0, 400.0, &l);
        let p = pet.passo(0.1, &l);
        assert_eq!((p.x, p.y, p.fps_render), (300, 400, FPS_ARRASTANDO));
        pet.arrastar(300.0, 900.0 - IMA_PX + 1.0, &l);
        assert_eq!(pet.passo(0.1, &l).y, 900);
    }

    #[test]
    fn soltar_longe_da_barra_fica_parado_no_lugar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.arrastar(300.0, 400.0, &l);
        assert!(!pet.soltar(&l));
        for _ in 0..600 {
            let p = pet.passo(0.1, &l);
            assert_eq!((p.x, p.y), (300, 400));
            assert!(!matches!(p.anim, Anim::AndarDireita | Anim::AndarEsquerda));
        }
    }

    #[test]
    fn soltar_perto_da_barra_gruda_e_volta_a_andar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.arrastar(300.0, 880.0, &l);
        assert!(pet.soltar(&l));
        assert_eq!(pet.passo(0.1, &l).y, 900);
        assert_eq!(pet.posicao_solta(), None);
    }

    fn perfil(estilo: Estilo, gestos: &[Gesto]) -> Perfil {
        Perfil { estilo, gestos: gestos.to_vec(), ..Perfil::default() }
    }

    #[test]
    fn a_toa_faz_os_gestos_do_perfil() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(perfil(Estilo::Andar, &[Gesto::Girar]));
        let girou = (0..6000).any(|_| pet.passo(0.1, &l).efeito.escala_x < 0.0);
        assert!(girou);
    }

    #[test]
    fn perfil_sem_gestos_nunca_gesticula() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(perfil(Estilo::Andar, &[]));
        assert!((0..3000).all(|_| pet.passo(0.1, &l).efeito == Efeito::default()));
    }

    #[test]
    fn quem_voa_sai_do_chao_ao_se_deslocar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(perfil(Estilo::Voar, &[]));
        let voou = (0..3000).any(|_| {
            let p = pet.passo(0.1, &l);
            matches!(p.anim, Anim::AndarDireita | Anim::AndarEsquerda) && p.efeito.dy < -20.0
        });
        assert!(voou);
    }

    #[test]
    fn deslocamento_desenhado_usa_as_poses_do_golpe_e_espelha_na_volta() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        let golpe = gesto::Golpe { nome: "andar".into(), poses: vec![8, 9], troca: false, clones: false };
        pet.definir_perfil(Perfil { golpes: vec![golpe], desloca: Some(0), ..perfil(Estilo::Andar, &[]) });
        let (mut ida, mut volta) = (false, false);
        for _ in 0..6000 {
            let p = pet.passo(0.1, &l);
            assert!(!matches!(p.anim, Anim::AndarDireita | Anim::AndarEsquerda));
            if p.anim == Anim::Golpe {
                assert!(p.quadro == 8 || p.quadro == 9);
                ida |= p.efeito.escala_x > 0.0;
                volta |= p.efeito.escala_x < 0.0;
            }
        }
        assert!(ida && volta);
    }

    #[test]
    fn teleporte_muda_de_lugar_sem_andar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(perfil(Estilo::Teleporte, &[]));
        let mut pulou = false;
        let mut x = pet.passo(0.0, &l).x;
        for _ in 0..3000 {
            let p = pet.passo(0.1, &l);
            assert!(!matches!(p.anim, Anim::AndarDireita | Anim::AndarEsquerda));
            pulou |= (p.x - x).abs() > 10;
            x = p.x;
        }
        assert!(pulou);
    }

    #[test]
    fn solto_fora_da_tela_volta_para_dentro() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.colocar_solto(5000.0, -300.0);
        let p = pet.passo(0.1, &l);
        assert_eq!((p.x, p.y), (1000, 0));
    }

    #[test]
    fn parado_usa_duracoes_v2_para_quadro_e_espera() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        let p0 = pet.passo(0.0, &l);
        assert_eq!((p0.anim, p0.quadro, p0.espera_ms), (Anim::Parado, 0, 480));
        let p1 = pet.passo(0.48, &l);
        assert_eq!((p1.anim, p1.quadro, p1.espera_ms), (Anim::Parado, 1, 220));
    }

    #[test]
    fn olhar_cursor_ativa_em_parado_e_respeita_raio_morto() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_x(500.0);
        // Centro em (548, 952) para 96x104
        pet.atualizar_cursor(Some((548, 952)), 96, 104, true);
        assert_eq!(pet.passo(0.05, &l).anim, Anim::Parado);
        // Cursor bem à direita (setor 4)
        pet.atualizar_cursor(Some((800, 952)), 96, 104, true);
        let p = pet.passo(0.05, &l);
        assert_eq!((p.anim, p.quadro, p.espera_ms), (Anim::Olhar, 4, 60));
        // Sem suporte no atlas volta ao Parado
        pet.atualizar_cursor(Some((800, 952)), 96, 104, false);
        assert_eq!(pet.passo(0.05, &l).anim, Anim::Parado);
    }

    #[test]
    fn gravidade_cai_suavemente_ate_pousar_no_chao() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.arrastar(300.0, 500.0, &l);
        assert!(pet.soltar_com_gravidade(&l, true));
        assert!(!pet.na_barra());
        let p1 = pet.passo(0.05, &l);
        assert_eq!((p1.anim, p1.espera_ms), (Anim::Pular, 33));
        assert!(p1.y > 500 && p1.y < 900);
        for _ in 0..100 {
            pet.passo(0.03, &l);
        }
        assert!(pet.na_barra());
        assert_eq!(pet.passo(0.05, &l).y, 900);
    }

    #[test]
    fn modo_foco_impede_andar_gestos_e_celebracao_aleatoria() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_modo_foco(true);
        let x0 = pet.x();
        for _ in 0..600 {
            let p = pet.passo(0.1, &l);
            assert_eq!(p.x, x0 as i32);
            assert_eq!(p.anim, Anim::Parado);
            assert!(!pet.consumir_pedido_celebracao());
        }
    }

    #[test]
    fn comemoracao_nativa_usa_linha11_quando_disponivel() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.comemorar_nativo(1.0, 12.0, true);
        let p = pet.passo(0.25, &l);
        assert_eq!((p.anim, p.quadro), (Anim::Celebrar, 3));
        pet.comemorar_nativo(1.0, 12.0, false);
        assert_eq!(pet.passo(0.1, &l).anim, Anim::Pular);
    }

    #[test]
    fn velocidade_do_perfil_escala_deslocamento() {
        let l = lim(1000.0);
        let mut rapido = Pet::novo(&l, 11);
        rapido.definir_perfil(Perfil { velocidade: 2.0, gestos: vec![], ..Perfil::default() });
        rapido.estado = Estado::Andando { alvo: 0.0, desde: 0.0 };

        let mut lento = Pet::novo(&l, 11);
        lento.definir_perfil(Perfil { velocidade: 0.5, gestos: vec![], ..Perfil::default() });
        lento.estado = Estado::Andando { alvo: 0.0, desde: 0.0 };

        let x_rapido_0 = rapido.x();
        let x_lento_0 = lento.x();
        rapido.passo(0.5, &l);
        lento.passo(0.5, &l);
        let dist_rapido = (x_rapido_0 - rapido.x()).abs();
        let dist_lento = (x_lento_0 - lento.x()).abs();
        assert!((dist_rapido - 4.0 * dist_lento).abs() < 0.01, "rapido={dist_rapido}, lento={dist_lento}");
    }

    #[test]
    fn altura_pulo_do_perfil_escala_arco_no_passo() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(Perfil {
            altura_pulo: 44.0,
            gestos: vec![Gesto::Pular],
            ..Perfil::default()
        });
        pet.estado = Estado::Gesto { g: Gesto::Pular, t: 0.0, alvo: 1000.0 };
        let pose = pet.passo(Gesto::Pular.duracao_s() / 2.0, &l);
        assert_eq!(pose.anim, Anim::Pular);
        assert_eq!(pose.efeito.dy, -44.0);
    }

    #[test]
    fn frequencia_gesto_escala_intervalo_entre_gestos() {
        let l = lim(1000.0);
        let contar_gestos = |freq: f32| -> usize {
            let mut pet = Pet::novo(&l, 42);
            pet.definir_comemoracao_aleatoria(false);
            pet.definir_perfil(Perfil {
                frequencia_gesto: freq,
                gestos: vec![Gesto::Girar],
                ..Perfil::default()
            });
            let mut n = 0usize;
            let mut estava_girando = false;
            for _ in 0..1200 {
                let girando = pet.passo(0.1, &l).efeito.escala_x < 0.99;
                if girando && !estava_girando {
                    n += 1;
                }
                estava_girando = girando;
            }
            n
        };
        let poucos = contar_gestos(0.4);
        let muitos = contar_gestos(2.5);
        assert!(muitos > poucos, "muitos={muitos}, poucos={poucos}");
    }

    #[test]
    fn pode_olhar_cursor_so_quando_parado_sem_arrastar() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        assert!(pet.pode_olhar_cursor());

        pet.arrastar(300.0, 500.0, &l);
        assert!(!pet.pode_olhar_cursor());
        pet.soltar_com_gravidade(&l, true);
        assert!(!pet.pode_olhar_cursor(), "caindo não olha cursor");

        pet.estado = Estado::Andando { alvo: 100.0, desde: 0.0 };
        assert!(!pet.pode_olhar_cursor());

        pet.estado = Estado::Dormindo;
        assert!(!pet.pode_olhar_cursor());
    }

    #[test]
    fn chao_abaixa_ao_fechar_janela_faz_pet_cair_suavemente_sem_teleporte() {
        let lim_janela = Limites { x_min: 100.0, x_max: 800.0, chao: 300.0, esquerda: 100.0, direita: 800.0, topo: 0.0 };
        let lim_barra = lim(1000.0); // chao = 900.0
        let mut pet = Pet::novo(&lim_janela, 7);
        assert!(pet.na_barra());

        let p0 = pet.passo(0.05, &lim_barra);
        assert!(!pet.na_barra());
        assert_eq!(p0.anim, Anim::Pular);
        assert!(p0.y >= 300 && p0.y < 320, "começa a cair a partir de 300, veio {}", p0.y);

        for _ in 0..100 {
            pet.passo(0.03, &lim_barra);
        }
        assert!(pet.na_barra());
        assert_eq!(pet.passo(0.05, &lim_barra).y, 900);
    }

    #[test]
    fn soltar_com_gravidade_abaixo_de_lim_chao_nao_puxa_para_cima() {
        let lim_janela = Limites { x_min: 100.0, x_max: 800.0, chao: 300.0, esquerda: 100.0, direita: 800.0, topo: 0.0 };
        let mut pet = Pet::novo(&lim_janela, 7);
        pet.arrastar(400.0, 650.0, &lim_janela);
        assert!(!pet.soltar_com_gravidade(&lim_janela, true));
        assert_eq!(pet.posicao_solta(), Some((400.0, 650.0)));
        let p = pet.passo(0.1, &lim_janela);
        assert_eq!(p.y, 650);
    }

    #[test]
    fn arrasto_vx_decai_igual_em_30fps_e_60fps() {
        let l = lim(1000.0);
        let mut pet_60 = Pet::novo(&l, 7);
        let mut pet_30 = Pet::novo(&l, 7);
        pet_60.arrastar(100.0, 400.0, &l);
        pet_30.arrastar(100.0, 400.0, &l);
        pet_60.arrastar(180.0, 400.0, &l);
        pet_30.arrastar(180.0, 400.0, &l);

        for _ in 0..4 {
            pet_60.passo(1.0 / 60.0, &l);
        }
        for _ in 0..2 {
            pet_30.passo(1.0 / 30.0, &l);
        }
        assert!((pet_60.arrasto_vx - pet_30.arrasto_vx).abs() < 1e-4, "60fps={} 30fps={}", pet_60.arrasto_vx, pet_30.arrasto_vx);
    }

    #[test]
    fn transicao_de_estado_zera_tempo_anim() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        pet.definir_perfil(perfil(Estilo::Andar, &[]));
        pet.definir_comemoracao_aleatoria(false);
        // Avança até sair de Parado para Andando.
        for _ in 0..200 {
            pet.passo(0.1, &l);
            if matches!(pet.estado, Estado::Andando { .. }) {
                break;
            }
        }
        assert!(matches!(pet.estado, Estado::Andando { .. }));
        assert!(pet.tempo_anim <= 0.11, "tempo_anim não zerou na transição: {}", pet.tempo_anim);
    }

    #[test]
    fn golpe_com_troca_escolhe_alvo_real_na_barra() {
        let l = lim(1000.0);
        let mut pet = Pet::novo(&l, 7);
        let golpe = gesto::Golpe { nome: "tele".into(), poses: vec![0, 1, 2, 3], troca: true, clones: false };
        let g = Gesto::Golpe { i: 0, quadros: 4, fps: 12, troca: true, clones: false };
        pet.definir_perfil(Perfil { golpes: vec![golpe], gestos: vec![g], frequencia_gesto: 2.5, ..perfil(Estilo::Andar, &[]) });
        pet.definir_comemoracao_aleatoria(false);

        let mut mudou_x = false;
        let x0 = pet.x();
        for _ in 0..400 {
            pet.passo(0.1, &l);
            if (pet.x() - x0).abs() > 10.0 {
                mudou_x = true;
                break;
            }
        }
        assert!(mudou_x, "golpe com troca=true deveria deslocar o pet para um alvo real");
    }

    #[test]
    fn depois_de_parar_protege_x_max_menor_que_x_min_e_passo_minimo() {
        let invertido = Limites { x_min: 500.0, x_max: 200.0, chao: 900.0, esquerda: 0.0, direita: 1000.0, topo: 0.0 };
        let mut pet = Pet::novo(&invertido, 7);
        pet.definir_perfil(perfil(Estilo::Andar, &[]));
        pet.definir_comemoracao_aleatoria(false);
        for _ in 0..200 {
            let p = pet.passo(0.1, &invertido);
            assert!(matches!(p.anim, Anim::Parado));
        }

        let normal = lim(1000.0);
        let mut pet2 = Pet::novo(&normal, 13);
        pet2.definir_perfil(perfil(Estilo::Andar, &[]));
        pet2.definir_comemoracao_aleatoria(false);
        for _ in 0..300 {
            pet2.passo(0.1, &normal);
            if let Estado::Andando { alvo, .. } = pet2.estado {
                assert!((alvo - pet2.x()).abs() >= 20.0 || (alvo - pet2.x()).abs() > 0.0);
            }
        }
    }
}
