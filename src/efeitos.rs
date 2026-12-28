//! Desenha o `Efeito` de um gesto sobre o quadro: escala/espelho ancorados nos pés, clones, transparência, aura e
//! fumaça.
//! Tudo em BGRA pré-multiplicado, num buffer reaproveitado entre quadros.
use crate::atlas::Quadro;
use crate::gesto::Efeito;

/// Abaixo disso a figurinha está de perfil no giro: fica invisível em vez de virar uma linha de 1 px.
const ESCALA_MIN: f32 = 0.05;
const ALFA_OPACO: u8 = 16;
const RAIO_AURA_PX: i32 = 2;
const ALFA_AURA: f32 = 0.8;
/// Dourado (B, G, R) da aura.
const COR_AURA: [f32; 3] = [0x30 as f32, 0xD8 as f32, 0xFF as f32];
const COR_FUMACA: f32 = 0xD0 as f32;
const ALFA_FUMACA: f32 = 0.85;
const NUVENS: usize = 3;
/// Clone effect: copies offset by this fraction of width on each side behind the original.
const DESLOCA_CLONE: f32 = 0.3;
const ALFA_CLONE: f32 = 0.85;

/// Buffers temporários reaproveitados entre quadros para evitar alocações em `clones` e `aura`.
#[derive(Default)]
pub struct ScratchEfeitos {
    base: Vec<u8>,
    opaco: Vec<bool>,
    aura_h: Vec<bool>,
}

/// Aplica `e` a `orig` e grava o resultado em `destino` (mesmo tamanho), reaproveitando os buffers de `scratch`.
pub fn aplicar_com_scratch(orig: &Quadro, e: &Efeito, t: f32, destino: &mut Quadro, scratch: &mut ScratchEfeitos) {
    let (l, a) = (orig.largura, orig.altura);
    destino.largura = l;
    destino.altura = a;
    destino.bgra.clear();
    destino.bgra.resize(orig.bgra.len(), 0);
    escalar(orig, e.escala_x, e.escala_y, &mut destino.bgra);
    if e.clones > 0.0 {
        clones(&mut destino.bgra, l, a, e.clones.min(1.0), &mut scratch.base);
    }
    if e.aura > 0.0 {
        aura(&mut destino.bgra, l, a, e.aura.min(1.0), &mut scratch.opaco, &mut scratch.aura_h);
    }
    if e.alfa < 1.0 {
        let f = e.alfa.max(0.0);
        destino.bgra.iter_mut().for_each(|c| *c = (*c as f32 * f) as u8);
    }
    if e.fumaca > 0.0 {
        fumaca(&mut destino.bgra, l, a, e.fumaca.min(1.0), t);
    }
}

/// Aplica `e` a `orig` e grava o resultado em `destino` (mesmo tamanho). `t` anima a fumaça.
#[cfg(test)]
pub fn aplicar(orig: &Quadro, e: &Efeito, t: f32, destino: &mut Quadro) {
    aplicar_com_scratch(orig, e, t, destino, &mut ScratchEfeitos::default());
}

/// Vizinho mais próximo, centro na horizontal e base (pés) fixa na vertical.
fn escalar(orig: &Quadro, ex: f32, ey: f32, dst: &mut [u8]) {
    if ex.abs() < ESCALA_MIN || ey < ESCALA_MIN {
        return;
    }
    if ex == 1.0 && ey == 1.0 {
        dst.copy_from_slice(&orig.bgra);
        return;
    }
    if ex == -1.0 && ey == 1.0 {
        let row_bytes = orig.largura as usize * 4;
        if row_bytes > 0 {
            for (src_row, dst_row) in orig.bgra.chunks_exact(row_bytes).zip(dst.chunks_exact_mut(row_bytes)) {
                for (dst_px, src_px) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4).rev()) {
                    dst_px.copy_from_slice(src_px);
                }
            }
        }
        return;
    }
    let (l, a) = (orig.largura as f32, orig.altura as f32);
    let cx = l / 2.0;
    for y in 0..orig.altura {
        let sy = a - (a - (y as f32 + 0.5)) / ey;
        if !(0.0..a).contains(&sy) {
            continue;
        }
        for x in 0..orig.largura {
            let sx = cx + (x as f32 + 0.5 - cx) / ex;
            if !(0.0..l).contains(&sx) {
                continue;
            }
            let de = ((sy as u32 * orig.largura + sx as u32) * 4) as usize;
            let para = ((y * orig.largura + x) * 4) as usize;
            dst[para..para + 4].copy_from_slice(&orig.bgra[de..de + 4]);
        }
    }
}

/// Uma cópia de cada lado, por baixo do que já está desenhado ("under" pré-multiplicado).
fn clones(bits: &mut [u8], l: u32, a: u32, intensidade: f32, base: &mut Vec<u8>) {
    base.clear();
    base.extend_from_slice(bits);
    let passo = (l as f32 * DESLOCA_CLONE).round() as i32;
    let k = intensidade * ALFA_CLONE;
    for lado in [-passo, passo] {
        for y in 0..a {
            for x in 0..l as i32 {
                let sx = x - lado;
                if sx < 0 || sx >= l as i32 {
                    continue;
                }
                let de = ((y * l) as i32 + sx) as usize * 4;
                let para = ((y * l) as i32 + x) as usize * 4;
                let livre = 1.0 - bits[para + 3] as f32 / 255.0;
                for c in 0..4 {
                    bits[para + c] = (bits[para + c] as f32 + base[de + c] as f32 * k * livre).min(255.0) as u8;
                }
            }
        }
    }
}

/// Brilho nos pixels transparentes a até `RAIO_AURA_PX` da silhueta usando dilatação 1D separável (H + V).
fn aura(bits: &mut [u8], l: u32, a: u32, intensidade: f32, opaco: &mut Vec<bool>, horiz: &mut Vec<bool>) {
    if l == 0 || a == 0 {
        return;
    }
    let total = (l * a) as usize;
    opaco.clear();
    opaco.extend(bits.chunks_exact(4).map(|p| p[3] >= ALFA_OPACO));
    horiz.clear();
    horiz.resize(total, false);

    let (lu, au) = (l as usize, a as usize);
    let r = RAIO_AURA_PX as usize;
    for y in 0..au {
        let row = y * lu;
        for x in 0..lu {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(lu - 1);
            horiz[row + x] = opaco[row + x0..=row + x1].iter().any(|&v| v);
        }
    }

    let alfa = intensidade * ALFA_AURA;
    for y in 0..au {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r).min(au - 1);
        let row = y * lu;
        for x in 0..lu {
            let i = row + x;
            if !opaco[i] && (y0..=y1).any(|vy| horiz[vy * lu + x]) {
                pintar_por_cima(&mut bits[i * 4..i * 4 + 4], COR_AURA, alfa);
            }
        }
    }
}

/// Nuvens cinza subindo a partir dos pés.
fn fumaca(bits: &mut [u8], l: u32, a: u32, intensidade: f32, t: f32) {
    let (lf, af) = (l as f32, a as f32);
    let raio = lf * 0.14 * (0.6 + 0.6 * intensidade);
    for n in 0..NUVENS {
        let lado = n as f32 - (NUVENS as f32 - 1.0) / 2.0;
        let subida = (t * 0.8 + n as f32 * 0.33).fract();
        let (cx, cy) = (lf / 2.0 + lado * lf * 0.22, af - raio - subida * af * 0.35);
        let (x0, x1) = ((cx - raio).max(0.0) as u32, ((cx + raio) as u32 + 1).min(l));
        let (y0, y1) = ((cy - raio).max(0.0) as u32, ((cy + raio) as u32 + 1).min(a));
        for y in y0..y1 {
            for x in x0..x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt() / raio;
                if d <= 1.0 {
                    let i = ((y * l + x) * 4) as usize;
                    let alfa = intensidade * ALFA_FUMACA * (1.0 - d * d);
                    pintar_por_cima(&mut bits[i..i + 4], [COR_FUMACA; 3], alfa);
                }
            }
        }
    }
}

/// "Over" pré-multiplicado de uma cor sólida com alfa `alfa` sobre o pixel.
fn pintar_por_cima(px: &mut [u8], cor: [f32; 3], alfa: f32) {
    let resto = 1.0 - alfa;
    for c in 0..3 {
        px[c] = (cor[c] * alfa + px[c] as f32 * resto).min(255.0) as u8;
    }
    px[3] = (255.0 * alfa + px[3] as f32 * resto).min(255.0) as u8;
}

#[cfg(test)]
mod testes {
    use super::*;

    /// 8×8 transparente com um único pixel opaco em (x, y), valor = 200.
    fn com_pixel(x: u32, y: u32) -> Quadro {
        let mut bgra = vec![0u8; 8 * 8 * 4];
        let i = ((y * 8 + x) * 4) as usize;
        bgra[i..i + 4].copy_from_slice(&[200; 4]);
        Quadro { largura: 8, altura: 8, bgra }
    }

    fn alfa(q: &Quadro, x: u32, y: u32) -> u8 {
        q.bgra[((y * q.largura + x) * 4 + 3) as usize]
    }

    fn aplicado(orig: &Quadro, e: Efeito) -> Quadro {
        let mut d = Quadro { largura: 0, altura: 0, bgra: Vec::new() };
        aplicar(orig, &e, 0.0, &mut d);
        d
    }

    #[test]
    fn clones_aparecem_dos_dois_lados_mais_apagados() {
        let orig = com_pixel(4, 4);
        let q = aplicado(&orig, Efeito { clones: 1.0, ..Efeito::default() });
        let passo = (8.0 * DESLOCA_CLONE).round() as u32;
        assert_eq!(alfa(&q, 4, 4), alfa(&orig, 4, 4));
        assert!(alfa(&q, 4 - passo, 4) > 0 && alfa(&q, 4 - passo, 4) < alfa(&orig, 4, 4));
        assert!(alfa(&q, 4 + passo, 4) > 0);
    }

    #[test]
    fn sem_efeito_copia_igual() {
        let q = com_pixel(2, 5);
        assert_eq!(aplicado(&q, Efeito::default()).bgra, q.bgra);
    }

    #[test]
    fn escala_negativa_espelha() {
        let d = aplicado(&com_pixel(1, 3), Efeito { escala_x: -1.0, ..Efeito::default() });
        assert_eq!((alfa(&d, 6, 3), alfa(&d, 1, 3)), (200, 0));
    }

    #[test]
    fn de_perfil_fica_invisivel() {
        let d = aplicado(&com_pixel(4, 4), Efeito { escala_x: 0.01, ..Efeito::default() });
        assert!(d.bgra.iter().all(|&c| c == 0));
    }

    #[test]
    fn esticar_mantem_os_pes_no_lugar() {
        let d = aplicado(&com_pixel(4, 7), Efeito { escala_y: 2.0, ..Efeito::default() });
        assert_eq!((alfa(&d, 4, 7), alfa(&d, 4, 6), alfa(&d, 4, 5)), (200, 200, 0));
    }

    #[test]
    fn transparencia_escurece_tudo_por_igual() {
        let d = aplicado(&com_pixel(4, 4), Efeito { alfa: 0.5, ..Efeito::default() });
        assert_eq!(&d.bgra[(4 * 8 + 4) * 4..][..4], &[100; 4]);
    }

    #[test]
    fn aura_contorna_a_silhueta_de_perto() {
        let d = aplicado(&com_pixel(4, 4), Efeito { aura: 1.0, ..Efeito::default() });
        assert_eq!(alfa(&d, 4, 4), 200, "o pet não muda");
        assert!(alfa(&d, 6, 4) > 0);
        assert_eq!(alfa(&d, 7, 4), 0);
    }

    #[test]
    fn fumaca_aparece_perto_dos_pes() {
        let vazio = Quadro { largura: 32, altura: 32, bgra: vec![0; 32 * 32 * 4] };
        let d = aplicado(&vazio, Efeito { fumaca: 1.0, ..Efeito::default() });
        assert!((24..32).any(|y| (0..32).any(|x| alfa(&d, x, y) > 0)));
        assert!((0..8).all(|y| (0..32).all(|x| alfa(&d, x, y) == 0)));
    }

    #[test]
    fn aplicar_com_scratch_reaproveita_capacidade_com_mesmo_resultado() {
        let orig = com_pixel(4, 4);
        let efeito = Efeito { clones: 1.0, aura: 1.0, ..Efeito::default() };
        let mut scratch = ScratchEfeitos::default();
        let mut d1 = Quadro { largura: 0, altura: 0, bgra: Vec::new() };
        aplicar_com_scratch(&orig, &efeito, 0.0, &mut d1, &mut scratch);
        let (cap_base, ptr_base) = (scratch.base.capacity(), scratch.base.as_ptr());
        let (cap_opaco, ptr_opaco) = (scratch.opaco.capacity(), scratch.opaco.as_ptr());
        assert!(cap_base >= orig.bgra.len());
        assert!(cap_opaco >= (orig.largura * orig.altura) as usize);

        let mut d2 = Quadro { largura: 0, altura: 0, bgra: Vec::new() };
        aplicar_com_scratch(&orig, &efeito, 0.0, &mut d2, &mut scratch);
        assert_eq!(d1.bgra, d2.bgra);
        assert_eq!(d1.bgra, aplicado(&orig, efeito).bgra);
        assert_eq!((scratch.base.capacity(), scratch.base.as_ptr()), (cap_base, ptr_base));
        assert_eq!((scratch.opaco.capacity(), scratch.opaco.as_ptr()), (cap_opaco, ptr_opaco));
    }

    fn aura_referencia_2d(bits: &mut [u8], l: u32, a: u32, intensidade: f32) {
        let opaco: Vec<bool> = bits.chunks_exact(4).map(|p| p[3] >= ALFA_OPACO).collect();
        let (li, ai) = (l as i32, a as i32);
        let perto = |x: i32, y: i32| {
            (-RAIO_AURA_PX..=RAIO_AURA_PX).any(|dy| {
                (-RAIO_AURA_PX..=RAIO_AURA_PX).any(|dx| {
                    let (vx, vy) = (x + dx, y + dy);
                    vx >= 0 && vy >= 0 && vx < li && vy < ai && opaco[(vy * li + vx) as usize]
                })
            })
        };
        let alfa = intensidade * ALFA_AURA;
        for y in 0..ai {
            for x in 0..li {
                let i = (y * li + x) as usize;
                if !opaco[i] && perto(x, y) {
                    pintar_por_cima(&mut bits[i * 4..i * 4 + 4], COR_AURA, alfa);
                }
            }
        }
    }

    #[test]
    fn aura_separavel_bate_pixel_a_pixel_com_referencia_2d() {
        let (l, a) = (15u32, 13u32);
        let mut orig = vec![0u8; (l * a * 4) as usize];
        for (px, py) in [(0, 0), (14, 0), (0, 12), (14, 12), (5, 6), (6, 6), (7, 9)] {
            let i = ((py * l + px) * 4) as usize;
            orig[i..i + 4].copy_from_slice(&[40, 80, 120, 200]);
        }
        let mut ref_bits = orig.clone();
        aura_referencia_2d(&mut ref_bits, l, a, 0.75);

        let mut opt_bits = orig;
        let mut opaco = Vec::new();
        let mut horiz = Vec::new();
        aura(&mut opt_bits, l, a, 0.75, &mut opaco, &mut horiz);

        assert_eq!(opt_bits, ref_bits);
    }

    #[test]
    fn fast_path_escala_identidade_e_espelho_bate_com_generico() {
        let mut orig = Quadro { largura: 7, altura: 5, bgra: vec![0; 7 * 5 * 4] };
        for i in 0..(7 * 5) {
            orig.bgra[i * 4..i * 4 + 4].copy_from_slice(&[(i * 7) as u8, (i * 11) as u8, (i * 13) as u8, 255]);
        }
        let id = aplicado(&orig, Efeito { escala_x: 1.0, escala_y: 1.0, ..Efeito::default() });
        assert_eq!(id.bgra, orig.bgra);

        let esp = aplicado(&orig, Efeito { escala_x: -1.0, escala_y: 1.0, ..Efeito::default() });
        for y in 0..5 {
            for x in 0..7 {
                let de = ((y * 7 + (6 - x)) * 4) as usize;
                let para = ((y * 7 + x) * 4) as usize;
                assert_eq!(&esp.bgra[para..para + 4], &orig.bgra[de..de + 4]);
            }
        }
    }
}
