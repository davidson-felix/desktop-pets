use crate::eventos::Reacao;
use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// Faixa transparente acima do pet onde o selo/balão é desenhado.
pub const MARGEM_PX: u32 = 26;
const RAIO_PX: f32 = 10.5;
const ESCALA_GLIFO: u32 = 2;
/// Sem evento nenhum por esse tempo, "codando" some (a sessão foi interrompida sem o Stop).
const CODANDO_EXPIRA_S: f32 = 600.0;
const PULSO_ESPERANDO_HZ: f32 = 1.0;
const MAX_CACHE_SELOS: usize = 24;

const FUNDO: [u8; 4] = [0xF5, 0xF5, 0xF5, 0xFF];
const BORDA: [u8; 4] = [0x30, 0x30, 0x30, 0xFF];
const FUNDO_BALAO: [u8; 4] = [0x2A, 0x1A, 0x1D, 0xFF];
const BORDA_BALAO: [u8; 4] = [0xF7, 0x55, 0xA8, 0xFF];
const SOMBRA_BALAO: [u8; 4] = [0x12, 0x0E, 0x16, 0xFF];
const COR_BALAO: [u8; 4] = [0xFF, 0xF3, 0xF5, 0xFF];
/// Folga entre a borda do balão e o texto.
const FOLGA_BALAO: u32 = 4;
const GLIFO_L: u32 = 5;
const GLIFO_A: u32 = 7;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Selo {
    Codando,
    Esperando,
    Pronto,
}

impl Selo {
    /// Glifo 5×5 ('X' = aceso) e cor BGRA com contraste WCAG AA contra `FUNDO` (`#F5F5F5`).
    fn glifo(self) -> ([&'static str; 5], [u8; 4]) {
        match self {
            Selo::Codando => ([".....", ".....", "X.X.X", ".....", "....."], [0xF6, 0x82, 0x3B, 0xFF]),
            // #C2410C -> BGR [0x0C, 0x41, 0xC2] (~4.94:1 sobre #F5F5F5)
            Selo::Esperando => (["..X..", "..X..", "..X..", ".....", "..X.."], [0x0C, 0x41, 0xC2, 0xFF]),
            // #15803D -> BGR [0x3D, 0x80, 0x15] (~4.52:1 sobre #F5F5F5)
            Selo::Pronto => (["....X", "...X.", "X.X..", ".X...", "....."], [0x3D, 0x80, 0x15, 0xFF]),
        }
    }
}

/// O que aparece na margem acima do pet: o selo de status ou, durante um gesto, um balão de fala (tem prioridade).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Marca<'a> {
    Selo(Selo),
    Balao(&'a str),
}

/// Status tracked from external hook events. "Done" persists until the next event or a click.
#[derive(Default)]
pub struct Status {
    selo: Option<Selo>,
    sem_evento_s: f32,
    tempo_s: f32,
}

impl Status {
    pub fn evento(&mut self, r: Reacao) {
        self.selo = match r {
            Reacao::Trabalhando | Reacao::Revisando => Some(Selo::Codando),
            Reacao::Esperando => Some(Selo::Esperando),
            Reacao::Comemorar => Some(Selo::Pronto),
            Reacao::Acenar => return,
        };
        self.sem_evento_s = 0.0;
    }

    pub fn mostra_pronto(&self) -> bool {
        self.selo == Some(Selo::Pronto)
    }

    /// Clique no pet = "já vi": apaga o "pronto".
    pub fn clique(&mut self) {
        if self.selo == Some(Selo::Pronto) {
            self.selo = None;
        }
    }

    /// Selo a desenhar agora (`Esperando` permanece continuamente visível).
    pub fn passo(&mut self, dt: f32) -> Option<Selo> {
        self.sem_evento_s += dt;
        self.tempo_s += dt;
        if self.selo == Some(Selo::Codando) && self.sem_evento_s >= CODANDO_EXPIRA_S {
            self.selo = None;
        }
        self.selo
    }
}

struct SeloCache {
    x_ini: u32,
    badge_w: u32,
    pixels: Vec<u8>,
}

static CACHE_SELOS: OnceLock<Mutex<Vec<((Selo, u32), Arc<SeloCache>)>>> = OnceLock::new();
static INICIO_PULSO: OnceLock<Instant> = OnceLock::new();

fn pulso_relogio() -> f32 {
    let inicio = INICIO_PULSO.get_or_init(Instant::now);
    let t = inicio.elapsed().as_secs_f32();
    0.5 + 0.5 * (t * PULSO_ESPERANDO_HZ * std::f32::consts::TAU).cos()
}

fn misturar_canal(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8
}

fn renderizar_selo_cache(largura: u32, selo: Selo) -> SeloCache {
    let (cx, cy) = (largura as f32 / 2.0, MARGEM_PX as f32 / 2.0);
    let x_ini = ((cx - (RAIO_PX + 1.5)).floor().max(0.0) as u32).min(largura);
    let x_fim = ((cx + (RAIO_PX + 1.5)).ceil().max(0.0) as u32).min(largura);
    let badge_w = x_fim.saturating_sub(x_ini);
    let mut pixels = vec![0u8; (badge_w * MARGEM_PX * 4) as usize];
    if badge_w == 0 {
        return SeloCache { x_ini, badge_w, pixels };
    }

    for y in 0..MARGEM_PX {
        for x in x_ini..x_fim {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cor = if d <= RAIO_PX - 1.75 {
                FUNDO
            } else if d <= RAIO_PX - 0.75 {
                let t = (d - (RAIO_PX - 1.75)).clamp(0.0, 1.0);
                [
                    misturar_canal(FUNDO[0], BORDA[0], t),
                    misturar_canal(FUNDO[1], BORDA[1], t),
                    misturar_canal(FUNDO[2], BORDA[2], t),
                    0xFF,
                ]
            } else if d <= RAIO_PX - 0.25 {
                BORDA
            } else if d <= RAIO_PX + 0.75 {
                let cov = (RAIO_PX + 0.75 - d).clamp(0.0, 1.0);
                let premul = |c: u8| (c as f32 * cov).round() as u8;
                [premul(BORDA[0]), premul(BORDA[1]), premul(BORDA[2]), (255.0 * cov).round() as u8]
            } else {
                continue;
            };
            pintar(&mut pixels, badge_w, x - x_ini, y, cor);
        }
    }

    let (linhas, cor) = selo.glifo();
    let lado = 5 * ESCALA_GLIFO;
    let (x0, y0) = ((largura.saturating_sub(lado)) / 2, (MARGEM_PX - lado) / 2);
    for (gy, linha) in linhas.iter().enumerate() {
        for (gx, c) in linha.bytes().enumerate() {
            if c != b'X' {
                continue;
            }
            for sy in 0..ESCALA_GLIFO {
                for sx in 0..ESCALA_GLIFO {
                    let px_x = x0 + gx as u32 * ESCALA_GLIFO + sx;
                    let px_y = y0 + gy as u32 * ESCALA_GLIFO + sy;
                    if px_x >= x_ini && px_x < x_fim {
                        pintar(&mut pixels, badge_w, px_x - x_ini, px_y, cor);
                    }
                }
            }
        }
    }
    SeloCache { x_ini, badge_w, pixels }
}

fn obter_selo_cache(largura: u32, selo: Selo) -> Arc<SeloCache> {
    let lock = CACHE_SELOS.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(mut lista) = lock.lock() {
        if let Some((_, cached)) = lista.iter().find(|(k, _)| *k == (selo, largura)) {
            return Arc::clone(cached);
        }
        let novo = Arc::new(renderizar_selo_cache(largura, selo));
        if lista.len() >= MAX_CACHE_SELOS {
            lista.remove(0);
        }
        lista.push(((selo, largura), Arc::clone(&novo)));
        return novo;
    }
    Arc::new(renderizar_selo_cache(largura, selo))
}

/// Desenha o selo centrado na margem usando cache pré-renderizado e transição suave na borda interna.
pub fn desenhar(bits: &mut [u8], largura: u32, selo: Selo) {
    let pulso = if selo == Selo::Esperando { pulso_relogio() } else { 1.0 };
    desenhar_com_pulso(bits, largura, selo, pulso);
}

fn desenhar_com_pulso(bits: &mut [u8], largura: u32, selo: Selo, pulso: f32) {
    let cache = obter_selo_cache(largura, selo);
    if cache.badge_w == 0 {
        return;
    }
    let fator = if selo == Selo::Esperando {
        0.78 + 0.22 * pulso.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let bw = cache.badge_w;
    for y in 0..MARGEM_PX {
        let src_row = (y * bw * 4) as usize;
        let dst_row = ((y * largura + cache.x_ini) * 4) as usize;
        let row_bytes = (bw * 4) as usize;
        let Some(dst_slice) = bits.get_mut(dst_row..dst_row + row_bytes) else { continue };
        let src_slice = &cache.pixels[src_row..src_row + row_bytes];
        for (dst_px, src_px) in dst_slice.chunks_exact_mut(4).zip(src_slice.chunks_exact(4)) {
            if src_px[3] == 0 {
                continue;
            }
            if fator >= 0.999 {
                dst_px.copy_from_slice(src_px);
            } else {
                dst_px[0] = (src_px[0] as f32 * fator).round() as u8;
                dst_px[1] = (src_px[1] as f32 * fator).round() as u8;
                dst_px[2] = (src_px[2] as f32 * fator).round() as u8;
                dst_px[3] = (src_px[3] as f32 * fator).round() as u8;
            }
        }
    }
}

fn normalizar_caractere_balao(c: char) -> char {
    match c {
        'Á' | 'À' | 'Â' | 'Ã' | 'Ä' | 'á' | 'à' | 'â' | 'ã' | 'ä' => 'A',
        'É' | 'È' | 'Ê' | 'Ë' | 'é' | 'è' | 'ê' | 'ë' => 'E',
        'Í' | 'Ì' | 'Î' | 'Ï' | 'í' | 'ì' | 'î' | 'ï' => 'I',
        'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'O',
        'Ú' | 'Ù' | 'Û' | 'Ü' | 'ú' | 'ù' | 'û' | 'ü' => 'U',
        'Ç' | 'ç' => 'C',
        'Ñ' | 'ñ' => 'N',
        _ => c.to_ascii_uppercase(),
    }
}

/// Glifos 5×7 nítidos do balão RPG; letra fora da lista vira espaço.
fn letra(c: char) -> [&'static str; 7] {
    match normalizar_caractere_balao(c) {
        'A' => [".XXX.", "X...X", "X...X", "XXXXX", "X...X", "X...X", "X...X"],
        'B' => ["XXXX.", "X...X", "X...X", "XXXX.", "X...X", "X...X", "XXXX."],
        'C' => [".XXXX", "X....", "X....", "X....", "X....", "X....", ".XXXX"],
        'D' => ["XXXX.", "X...X", "X...X", "X...X", "X...X", "X...X", "XXXX."],
        'E' => ["XXXXX", "X....", "X....", "XXXX.", "X....", "X....", "XXXXX"],
        'F' => ["XXXXX", "X....", "X....", "XXXX.", "X....", "X....", "X...."],
        'G' => [".XXXX", "X....", "X....", "X..XX", "X...X", "X...X", ".XXXX"],
        'H' => ["X...X", "X...X", "X...X", "XXXXX", "X...X", "X...X", "X...X"],
        'I' => [".XXX.", "..X..", "..X..", "..X..", "..X..", "..X..", ".XXX."],
        'J' => ["..XXX", "...X.", "...X.", "...X.", "X..X.", "X..X.", ".XX.."],
        'K' => ["X...X", "X..X.", "X.X..", "XX...", "X.X..", "X..X.", "X...X"],
        'L' => ["X....", "X....", "X....", "X....", "X....", "X....", "XXXXX"],
        'M' => ["X...X", "XX.XX", "X.X.X", "X...X", "X...X", "X...X", "X...X"],
        'N' => ["X...X", "XX..X", "X.X.X", "X..XX", "X...X", "X...X", "X...X"],
        'O' => [".XXX.", "X...X", "X...X", "X...X", "X...X", "X...X", ".XXX."],
        'P' => ["XXXX.", "X...X", "X...X", "XXXX.", "X....", "X....", "X...."],
        'Q' => [".XXX.", "X...X", "X...X", "X...X", "X.X.X", "X..X.", ".XX.X"],
        'R' => ["XXXX.", "X...X", "X...X", "XXXX.", "X.X..", "X..X.", "X...X"],
        'S' => [".XXXX", "X....", "X....", ".XXX.", "....X", "....X", "XXXX."],
        'T' => ["XXXXX", "..X..", "..X..", "..X..", "..X..", "..X..", "..X.."],
        'U' => ["X...X", "X...X", "X...X", "X...X", "X...X", "X...X", ".XXX."],
        'V' => ["X...X", "X...X", "X...X", "X...X", "X...X", ".X.X.", "..X.."],
        'W' => ["X...X", "X...X", "X...X", "X...X", "X.X.X", "XX.XX", "X...X"],
        'X' => ["X...X", "X...X", ".X.X.", "..X..", ".X.X.", "X...X", "X...X"],
        'Y' => ["X...X", "X...X", ".X.X.", "..X..", "..X..", "..X..", "..X.."],
        'Z' => ["XXXXX", "....X", "...X.", "..X..", ".X...", "X....", "XXXXX"],
        '0' => [".XXX.", "X..XX", "X.X.X", "X.X.X", "XX..X", "X...X", ".XXX."],
        '1' => ["..X..", ".XX..", "..X..", "..X..", "..X..", "..X..", ".XXX."],
        '2' => [".XXX.", "X...X", "....X", "..XX.", ".X...", "X....", "XXXXX"],
        '3' => ["XXXX.", "....X", "....X", ".XXX.", "....X", "....X", "XXXX."],
        '4' => ["X...X", "X...X", "X...X", "XXXXX", "....X", "....X", "....X"],
        '5' => ["XXXXX", "X....", "X....", "XXXX.", "....X", "....X", "XXXX."],
        '6' => [".XXX.", "X....", "X....", "XXXX.", "X...X", "X...X", ".XXX."],
        '7' => ["XXXXX", "....X", "...X.", "..X..", ".X...", ".X...", ".X..."],
        '8' => [".XXX.", "X...X", "X...X", ".XXX.", "X...X", "X...X", ".XXX."],
        '9' => [".XXX.", "X...X", "X...X", ".XXXX", "....X", "....X", ".XXX."],
        '!' => ["..X..", "..X..", "..X..", "..X..", "..X..", ".....", "..X.."],
        '?' => [".XXX.", "X...X", "....X", "..XX.", "..X..", ".....", "..X.."],
        '.' => [".....", ".....", ".....", ".....", ".....", ".XX..", ".XX.."],
        ',' => [".....", ".....", ".....", ".....", "..X..", "..X..", ".X..."],
        '\'' => ["..X..", "..X..", ".X...", ".....", ".....", ".....", "....."],
        '-' => [".....", ".....", ".....", ".XXX.", ".....", ".....", "....."],
        '=' => [".....", ".....", "XXXXX", ".....", "XXXXX", ".....", "....."],
        ':' => [".....", "..X..", "..X..", ".....", "..X..", "..X..", "....."],
        '+' => [".....", "..X..", "..X..", "XXXXX", "..X..", "..X..", "....."],
        '/' => ["....X", "....X", "...X.", "..X..", ".X...", "X....", "X...."],
        '(' => ["...X.", "..X..", ".X...", ".X...", ".X...", "..X..", "...X."],
        ')' => [".X...", "..X..", "...X.", "...X.", "...X.", "..X..", ".X..."],
        '%' => ["XX..X", "XX..X", "...X.", "..X..", ".X...", "X..XX", "X..XX"],
        '_' => [".....", ".....", ".....", ".....", ".....", ".....", "XXXXX"],
        _ => [".....", ".....", ".....", ".....", ".....", ".....", "....."],
    }
}

fn max_chars_balao(largura: u32) -> usize {
    (largura.saturating_sub(2 * FOLGA_BALAO).saturating_add(1) / (GLIFO_L + 1)) as usize
}

fn truncar_texto_balao(texto: &str, largura: u32) -> Cow<'_, str> {
    let max_chars = max_chars_balao(largura);
    let total = texto.chars().count();
    if total <= max_chars {
        return Cow::Borrowed(texto);
    }
    if max_chars >= 3 {
        let mut out: String = texto.chars().take(max_chars - 2).collect();
        out.push_str("..");
        Cow::Owned(out)
    } else {
        Cow::Owned(texto.chars().take(max_chars).collect())
    }
}

fn escala_balao(texto: &str, largura: u32) -> u32 {
    let chars = texto.chars().count().max(1) as u32;
    let largura_2x = (chars * (GLIFO_L + 1) - 1) * 2 + 2 * FOLGA_BALAO;
    if largura_2x < largura {
        2
    } else {
        1
    }
}

/// Balão estilo caixa de diálogo RPG 16-bit (fonte 5×7 nítida com escala 2× para textos curtos e 1× com reticências `..` se exceder).
pub fn desenhar_balao(bits: &mut [u8], largura: u32, texto: &str) {
    let texto_eff = truncar_texto_balao(texto, largura);
    let esc = escala_balao(&texto_eff, largura);
    let passo = (GLIFO_L + 1) * esc;
    let texto_l = (texto_eff.chars().count() as u32 * passo).saturating_sub(esc);
    let bl = (texto_l + 2 * FOLGA_BALAO).min(largura);
    let ba = (GLIFO_A * esc + 2 * FOLGA_BALAO).min(MARGEM_PX);
    let (bx, by) = ((largura - bl) / 2, (MARGEM_PX - ba) / 2);
    if by + ba < MARGEM_PX {
        for x in (bx + 1)..(bx + bl + 1).min(largura) {
            pintar(bits, largura, x, by + ba, SOMBRA_BALAO);
        }
    }
    if bx + bl < largura {
        for y in (by + 1)..(by + ba + 1).min(MARGEM_PX) {
            pintar(bits, largura, bx + bl, y, SOMBRA_BALAO);
        }
    }
    for y in by..by + ba {
        for x in bx..bx + bl {
            let borda = y == by || y == by + ba - 1 || x == bx || x == bx + bl - 1;
            pintar(bits, largura, x, y, if borda { BORDA_BALAO } else { FUNDO_BALAO });
        }
    }
    let (x0, y0) = (bx + FOLGA_BALAO, by + FOLGA_BALAO);
    let max_x = bx + bl.saturating_sub(1);
    let max_y = by + ba.saturating_sub(1);
    for (i, c) in texto_eff.chars().enumerate() {
        let xl = x0 + i as u32 * passo;
        for (gy, linha) in letra(c).iter().enumerate() {
            for (gx, b) in linha.bytes().enumerate() {
                if b == b'X' {
                    pintar_bloco(bits, largura, xl + gx as u32 * esc, y0 + gy as u32 * esc, esc, max_x, max_y, COR_BALAO);
                }
            }
        }
    }
}

/// Um "pixel" do glifo: quadrado de lado `esc`, recortado dentro das bordas do balão.
fn pintar_bloco(bits: &mut [u8], largura: u32, x: u32, y: u32, esc: u32, max_x: u32, max_y: u32, cor: [u8; 4]) {
    for sy in 0..esc {
        for sx in 0..esc {
            if x + sx < max_x && y + sy < max_y {
                pintar(bits, largura, x + sx, y + sy, cor);
            }
        }
    }
}

fn pintar(bits: &mut [u8], largura: u32, x: u32, y: u32, cor: [u8; 4]) {
    if x >= largura {
        return;
    }
    let i = ((y * largura + x) * 4) as usize;
    if let Some(px) = bits.get_mut(i..i + 4) {
        px.copy_from_slice(&cor);
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn luminancia_relativa(bgr: [u8; 4]) -> f32 {
        let ch = |c: u8| {
            let s = c as f32 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(bgr[2]) + 0.7152 * ch(bgr[1]) + 0.0722 * ch(bgr[0])
    }

    fn razao_contraste(a: [u8; 4], b: [u8; 4]) -> f32 {
        let (la, lb) = (luminancia_relativa(a), luminancia_relativa(b));
        let (maior, menor) = if la > lb { (la, lb) } else { (lb, la) };
        (maior + 0.05) / (menor + 0.05)
    }

    #[test]
    fn selos_esperando_e_pronto_atendem_contraste_wcag_aa() {
        let (_, cor_esp) = Selo::Esperando.glifo();
        let (_, cor_pro) = Selo::Pronto.glifo();
        assert_eq!(cor_esp, [0x0C, 0x41, 0xC2, 0xFF]);
        assert_eq!(cor_pro, [0x3D, 0x80, 0x15, 0xFF]);
        assert!(razao_contraste(cor_esp, FUNDO) >= 4.5);
        assert!(razao_contraste(cor_pro, FUNDO) >= 4.5);
    }

    #[test]
    fn eventos_viram_selos() {
        let mut s = Status::default();
        assert_eq!(s.passo(0.0), None);
        s.evento(Reacao::Trabalhando);
        assert_eq!(s.passo(0.1), Some(Selo::Codando));
        s.evento(Reacao::Comemorar);
        assert_eq!(s.passo(0.1), Some(Selo::Pronto));
    }

    #[test]
    fn pronto_fica_ate_um_clique_ou_evento() {
        let mut s = Status::default();
        s.evento(Reacao::Comemorar);
        assert_eq!(s.passo(3600.0), Some(Selo::Pronto));
        assert!(s.mostra_pronto());
        s.clique();
        assert_eq!(s.passo(0.1), None);
        assert!(!s.mostra_pronto());
    }

    #[test]
    fn clique_nao_apaga_esperando() {
        let mut s = Status::default();
        s.evento(Reacao::Esperando);
        s.clique();
        assert_eq!(s.passo(0.1), Some(Selo::Esperando));
    }

    #[test]
    fn esperando_fica_continuamente_visivel_e_pulsa_suavemente() {
        let mut s = Status::default();
        s.evento(Reacao::Esperando);
        assert_eq!(s.passo(0.1), Some(Selo::Esperando));
        assert_eq!(s.passo(0.5), Some(Selo::Esperando));
        assert_eq!(s.passo(0.5), Some(Selo::Esperando));

        let largura = 96;
        let mut b_alto = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        let mut b_baixo = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_com_pulso(&mut b_alto, largura, Selo::Esperando, 1.0);
        desenhar_com_pulso(&mut b_baixo, largura, Selo::Esperando, 0.0);

        let centro = (((MARGEM_PX / 2) * largura + (largura / 2)) * 4) as usize;
        assert_eq!(b_alto[centro + 3], 0xFF);
        assert!(b_baixo[centro + 3] >= 180, "esperando nunca deve sumir");
        assert!(b_baixo[centro + 3] < b_alto[centro + 3], "pulso deve modular alfa/tom");
    }

    #[test]
    fn borda_interna_do_selo_tem_transicao_suave_entre_fundo_e_borda() {
        let largura = 96;
        let mut bits = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar(&mut bits, largura, Selo::Codando);
        let cy = MARGEM_PX / 2;
        let tem_intermediario = (0..largura).any(|x| {
            let px = &bits[((cy * largura + x) * 4) as usize..][..4];
            px[3] == 0xFF && px[0] > BORDA[0] && px[0] < FUNDO[0]
        });
        assert!(tem_intermediario, "esperava pixels de transição suave na borda interna");
    }

    #[test]
    fn codando_some_sem_eventos_por_10_min() {
        let mut s = Status::default();
        s.evento(Reacao::Trabalhando);
        assert_eq!(s.passo(CODANDO_EXPIRA_S - 1.0), Some(Selo::Codando));
        assert_eq!(s.passo(2.0), None);
    }

    #[test]
    fn aceno_nao_mexe_no_selo() {
        let mut s = Status::default();
        s.evento(Reacao::Comemorar);
        s.evento(Reacao::Acenar);
        assert_eq!(s.passo(0.1), Some(Selo::Pronto));
    }

    #[test]
    fn desenho_fica_na_margem_e_centrado() {
        let largura = 96;
        let mut bits = vec![0u8; (largura * (MARGEM_PX + 4) * 4) as usize];
        desenhar(&mut bits, largura, Selo::Pronto);
        let alfa = |x: u32, y: u32| bits[((y * largura + x) * 4 + 3) as usize];
        assert_eq!(alfa(largura / 2, MARGEM_PX / 2), 0xFF);
        assert_eq!(alfa(0, 0), 0);
        assert!((MARGEM_PX..MARGEM_PX + 4).all(|y| (0..largura).all(|x| alfa(x, y) == 0)));
    }

    #[test]
    fn balao_fica_na_margem_e_centrado() {
        let largura = 96;
        let mut bits = vec![0u8; (largura * (MARGEM_PX + 2) * 4) as usize];
        desenhar_balao(&mut bits, largura, "YAY!");
        let alfa = |x: u32, y: u32| bits[((y * largura + x) * 4 + 3) as usize];
        assert_eq!(alfa(largura / 2, MARGEM_PX / 2), 0xFF);
        assert_eq!(alfa(0, MARGEM_PX / 2), 0);
        assert!((MARGEM_PX..MARGEM_PX + 2).all(|y| (0..largura).all(|x| alfa(x, y) == 0)));
        desenhar_balao(&mut vec![0u8; (8 * MARGEM_PX * 4) as usize], 8, "YAY!");
    }

    #[test]
    fn janela_estreita_nao_estoura() {
        let mut bits = vec![0u8; (8 * MARGEM_PX * 4) as usize];
        desenhar(&mut bits, 8, Selo::Codando);
    }

    fn tem_pixel_azul_no_balao(texto: &str) -> bool {
        let largura = 160;
        let mut bits = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_balao(&mut bits, largura, texto);
        bits.chunks_exact(4).any(|px| px == COR_BALAO)
    }

    #[test]
    fn fonte_pixel_cobre_letras_digitos_pontuacao_e_acentos() {
        for c in ('A'..='Z')
            .chain('a'..='z')
            .chain('0'..='9')
            .chain("!?. ,'-=:+/()%_".chars())
            .chain("ÁÀÂÃÉÊÍÓÔÕÚÇÑáàâãéêíóôõúçñ".chars())
        {
            if c == ' ' {
                assert!(!tem_pixel_azul_no_balao(" "));
                continue;
            }
            let s = c.to_string();
            assert!(tem_pixel_azul_no_balao(&s), "caractere '{c}' não desenhou pixels no balão");
        }
        assert!(tem_pixel_azul_no_balao("AÇÃÓ ÓRBITA!"));
        assert!(tem_pixel_azul_no_balao("E = MC2?"));
        assert!(tem_pixel_azul_no_balao("100% (A+B)/C_D"));
    }

    #[test]
    fn balao_trunca_texto_longo_com_reticencias_limpas() {
        let t = truncar_texto_balao("ESTA MENSAGEM E MUITO LONGA PARA CABER AQUI", 96);
        assert!(t.ends_with(".."));
        assert_eq!(t.chars().count(), max_chars_balao(96));

        let largura = 96;
        let mut bits = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_balao(&mut bits, largura, "ESTA MENSAGEM E MUITO LONGA PARA CABER AQUI");
        // Bordas externas laterais preservadas (texto não vaza sobre a borda).
        let cy = MARGEM_PX / 2;
        let xs_borda: Vec<u32> = (0..largura)
            .filter(|&x| bits[((cy * largura + x) * 4) as usize..][..4] == BORDA_BALAO)
            .collect();
        assert!(xs_borda.len() >= 2);
    }

    #[test]
    fn balao_rpg_tem_borda_violeta_e_fundo_escuro_contrastado() {
        let largura = 128;
        let mut bits = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_balao(&mut bits, largura, "OKAY.");
        assert!(bits.chunks_exact(4).any(|px| px == BORDA_BALAO));
        assert!(bits.chunks_exact(4).any(|px| px == FUNDO_BALAO));
        assert!(bits.chunks_exact(4).any(|px| px == COR_BALAO));
    }

    #[test]
    fn balao_5x7_adapta_escala_para_textos_curtos_e_longos() {
        assert_eq!(escala_balao("HI!", 120), 2);
        assert_eq!(escala_balao("HELLO ENGINE!", 120), 1);

        let largura = 120;
        let mut curto = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_balao(&mut curto, largura, "HI!");
        assert!(curto.chunks_exact(4).any(|px| px == COR_BALAO));

        let mut longo = vec![0u8; (largura * MARGEM_PX * 4) as usize];
        desenhar_balao(&mut longo, largura, "HELLO ENGINE!");
        let xs: Vec<u32> = (0..largura)
            .filter(|&x| (0..MARGEM_PX).any(|y| longo[((y * largura + x) * 4) as usize..][..4] == COR_BALAO))
            .collect();
        assert!(!xs.is_empty());
        assert!(*xs.first().unwrap() > 0 && *xs.last().unwrap() < largura - 1);
    }
}
