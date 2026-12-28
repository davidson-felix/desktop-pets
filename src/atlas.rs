use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{imageops, imageops::FilterType, ExtendedColorType, ImageEncoder, RgbaImage};
use serde::Deserialize;
#[cfg(test)]
use std::borrow::Cow;
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

pub const CELULA_L: u32 = 192;
pub const CELULA_A: u32 = 208;
pub const MAX_LADO_IMAGEM_SEGURO: u32 = 8192;
pub const MAX_BYTES_IMAGEM_SEGURO: u64 = 64 * 1024 * 1024;
const COLUNAS_FOLHA: u32 = 8;
const LINHAS_V1: u32 = 9;
const LINHAS_V2: u32 = 11;
const LINHAS_V2_CELEBRAR: u32 = 12;
const LARGURA_FOLHA: u32 = 1536;
const ALTURA_V1: u32 = 1872;
const ALTURA_V2: u32 = 2288;
const ALTURA_V2_CELEBRAR: u32 = 2496;
const ALFA_VISIVEL: u8 = 16;
const DUO_ALTURA_ALVO: f32 = 198.0;
const DUO_LARGURA_MAX: f32 = 188.0;
const DUO_PE_Y: u32 = 203;
/// Frame counts for rows 0-8 of the v2 sprite atlas format (rows 9-10 are 16 look poses; row 11 is celebration).
const QUADROS_POR_LINHA: [usize; 9] = [6, 8, 8, 4, 5, 8, 6, 6, 6];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anim {
    Parado = 0,
    AndarDireita = 1,
    AndarEsquerda = 2,
    Acenar = 3,
    Pular = 4,
    Falhar = 5,
    Esperar = 6,
    Trabalhar = 7,
    Revisar = 8,
    /// Fora da folha padrão (vem de `especial`); sem a dança carregada, mostra o pulo.
    Dancar = 9,
    /// Pose da folha de golpes (`Pose.quadro` = número da pose); sem a folha, mostra o pulo.
    Golpe = 10,
    /// 16 poses for 360-degree cursor tracking (rows 9-10 of the v2 sprite atlas format).
    Olhar = 11,
    /// Celebração embutida (linha 11 da folha 1536×2496).
    Celebrar = 12,
}

/// Um quadro pronto para `UpdateLayeredWindow`: BGRA com alfa pré-multiplicado.
pub struct Quadro {
    pub largura: u32,
    pub altura: u32,
    pub bgra: Vec<u8>,
}

pub struct Atlas {
    linhas: Vec<Vec<Quadro>>,
    olhar: Vec<Quadro>,
    celebracao: Vec<Quadro>,
}

fn validar_dimensoes_folha(l: u32, a: u32) -> Result<(), String> {
    if l != LARGURA_FOLHA || (a != ALTURA_V1 && a != ALTURA_V2 && a != ALTURA_V2_CELEBRAR) {
        return Err(format!("folha com tamanho inesperado {l}x{a}"));
    }
    Ok(())
}

fn validar_folha(img: &RgbaImage) -> Result<(), String> {
    validar_dimensoes_folha(img.width(), img.height())
}

/// Lê apenas o cabeçalho da imagem (`into_dimensions()`) e valida contra `(max_l, max_a)` e
/// `MAX_BYTES_IMAGEM_SEGURO` antes de alocar buffer de pixels (mitiga bombas CWE-409).
pub fn ler_dimensoes_imagem(caminho: &Path, max_l: u32, max_a: u32) -> Result<(u32, u32), String> {
    let reader = image::ImageReader::open(caminho)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w > max_l || h > max_a {
        return Err(format!("dimensões {w}x{h} fora do limite permitido ({max_l}x{max_a})"));
    }
    let bytes = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
    if bytes > MAX_BYTES_IMAGEM_SEGURO {
        return Err(format!("imagem {w}x{h} excede limite seguro de memória ({bytes} bytes)"));
    }
    Ok((w, h))
}

/// Valida dimensões via cabeçalho (`into_dimensions()`) antes de decodificar pixels para `RgbaImage`.
pub fn abrir_imagem_segura(caminho: &Path, max_l: u32, max_a: u32) -> Result<RgbaImage, String> {
    ler_dimensoes_imagem(caminho, max_l, max_a)?;
    let img = image::ImageReader::open(caminho)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    Ok(img.into_rgba8())
}

fn quadro_tem_pixels(q: &Quadro) -> bool {
    q.bgra.chunks_exact(4).any(|p| p[3] >= ALFA_VISIVEL)
}

/// Frame duration table (ms) for the v2 sprite atlas format.
pub fn duracoes_ms(anim: Anim) -> &'static [u16] {
    match anim {
        Anim::Parado => &[480, 220, 220, 260, 260, 520],
        Anim::AndarDireita | Anim::AndarEsquerda => &[200, 200, 200, 200, 200, 200, 200, 300],
        Anim::Acenar => &[240, 240, 240, 420],
        Anim::Pular => &[200, 200, 220, 200, 380],
        Anim::Falhar => &[220, 220, 220, 220, 220, 220, 220, 360],
        Anim::Esperar => &[260, 260, 260, 260, 260, 420],
        Anim::Trabalhar => &[220, 220, 220, 220, 220, 360],
        Anim::Revisar => &[260, 260, 260, 260, 260, 420],
        Anim::Dancar | Anim::Golpe | Anim::Olhar | Anim::Celebrar => &[220],
    }
}

/// Devolve `(indice_quadro, ms_ate_proximo_quadro)` para `anim` no tempo `tempo_s`.
pub fn quadro_no_tempo(anim: Anim, tempo_s: f32) -> (usize, u32) {
    let durs = duracoes_ms(anim);
    let total: u64 = durs.iter().map(|&d| d as u64).sum();
    if total == 0 {
        return (0, 140);
    }
    let ms = (tempo_s.max(0.0) * 1000.0).round() as u64 % total;
    let mut acc = 0u64;
    for (i, &d) in durs.iter().enumerate() {
        let fim = acc + d as u64;
        if ms < fim {
            return (i, (fim - ms).max(1) as u32);
        }
        acc = fim;
    }
    (0, durs[0].max(1) as u32)
}

/// Setor de olhar 360° (0..16, sentido horário a cada 22.5° começando em 0 = cima/12h, 4 = direita, 8 = baixo,
/// 12 = esquerda) com histerese no raio morto (`1.15×` para entrar, `0.85×` para sair).
pub fn setor_cursor(dx: f32, dy: f32, raio_morto: f32, atual: Option<usize>) -> Option<usize> {
    let dist = (dx * dx + dy * dy).sqrt();
    match atual {
        None if dist <= raio_morto * 1.15 => return None,
        Some(_) if dist < raio_morto * 0.85 => return None,
        _ => {}
    }
    let ang = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
    let passo = std::f32::consts::TAU / 16.0;
    let setor = ((ang + passo * 0.5) / passo).floor() as usize % 16;
    Some(setor)
}

/// Linha Y mais baixa (0..CELULA_A) com pixel opaco (`alpha >= 16`) dentro da célula (`col`, `linha`).
pub fn deslocamento_pe_celula(img: &RgbaImage, col: u32, linha: u32) -> Option<u32> {
    let x0 = col.checked_mul(CELULA_L)?;
    let y0 = linha.checked_mul(CELULA_A)?;
    if x0 + CELULA_L > img.width() || y0 + CELULA_A > img.height() {
        return None;
    }
    for y in (0..CELULA_A).rev() {
        for x in 0..CELULA_L {
            if img.get_pixel(x0 + x, y0 + y).0[3] >= ALFA_VISIVEL {
                return Some(y);
            }
        }
    }
    None
}

fn dimensoes_escaladas(escala: f32) -> (u32, u32) {
    let destino_l = ((CELULA_L as f32 * escala).round() as u32).max(1);
    let destino_a = ((CELULA_A as f32 * escala).round() as u32).max(1);
    (destino_l, destino_a)
}

fn bbox_opaco_celula(img: &RgbaImage, col: u32, linha: u32) -> Option<(u32, u32, u32, u32)> {
    let x0 = col.checked_mul(CELULA_L)?;
    let y0 = linha.checked_mul(CELULA_A)?;
    if x0 + CELULA_L > img.width() || y0 + CELULA_A > img.height() {
        return None;
    }
    let (mut min_x, mut min_y) = (CELULA_L, CELULA_A);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut achou = false;
    for y in 0..CELULA_A {
        for x in 0..CELULA_L {
            if img.get_pixel(x0 + x, y0 + y).0[3] >= ALFA_VISIVEL {
                achou = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    achou.then_some((min_x, min_y, max_x, max_y))
}

fn fator_escala_duo(img: &RgbaImage) -> Option<f32> {
    let mut larguras = Vec::new();
    let mut alturas = Vec::new();
    let mut tem_transparencia = false;
    for &(linha, colunas) in &[(0u32, 6u32), (1, 8), (2, 8)] {
        for col in 0..colunas {
            let x0 = col * CELULA_L;
            let y0 = linha * CELULA_A;
            if x0 + CELULA_L > img.width() || y0 + CELULA_A > img.height() {
                continue;
            }
            if !tem_transparencia {
                'busca_alpha: for y in 0..CELULA_A {
                    for x in 0..CELULA_L {
                        if img.get_pixel(x0 + x, y0 + y).0[3] < ALFA_VISIVEL {
                            tem_transparencia = true;
                            break 'busca_alpha;
                        }
                    }
                }
            }
            if let Some((l, t, r, b)) = bbox_opaco_celula(img, col, linha) {
                larguras.push(r - l + 1);
                alturas.push(b - t + 1);
            }
        }
    }
    if larguras.is_empty() || !tem_transparencia {
        return None;
    }
    larguras.sort_unstable();
    alturas.sort_unstable();
    let med_w = larguras[larguras.len() / 2];
    let med_h = alturas[alturas.len() / 2];
    let f = (DUO_ALTURA_ALVO / med_h as f32).min(DUO_LARGURA_MAX / med_w as f32).clamp(0.85, 1.65);
    if (f - 1.0).abs() < 0.02 {
        None
    } else {
        Some(f)
    }
}

/// True only for classic large-block pixel art sprites, distinguishing them from smooth HD illustrations.
pub fn eh_pixel_art(img: &RgbaImage) -> bool {
    let cw = CELULA_L.min(img.width());
    let ch = CELULA_A.min(img.height());
    if cw < 2 || ch == 0 {
        return false;
    }
    let mut unicos: Vec<[u8; 4]> = Vec::with_capacity(49);
    let mut iguais_x = 0usize;
    let mut total_x = 0usize;
    for y in 0..ch {
        for x in 0..cw {
            let p = img.get_pixel(x, y).0;
            if p[3] < ALFA_VISIVEL {
                continue;
            }
            if !unicos.contains(&p) {
                unicos.push(p);
                if unicos.len() > 48 {
                    return false;
                }
            }
            if x + 1 < cw {
                let prox = img.get_pixel(x + 1, y).0;
                if prox[3] >= ALFA_VISIVEL {
                    total_x += 1;
                    if p == prox {
                        iguais_x += 1;
                    }
                }
            }
        }
    }
    !unicos.is_empty() && total_x > 0 && (iguais_x as f32 / total_x as f32) >= 0.75
}

fn premultiplicar_recorte(src: &RgbaImage, x0: u32, y0: u32, l: u32, a: u32) -> RgbaImage {
    let mut pm = RgbaImage::new(l, a);
    let src_l = src.width() as usize;
    let src_raw = src.as_raw();
    let dst_raw = pm.as_mut();
    let row_bytes = (l as usize) * 4;
    for dy in 0..a as usize {
        let s_off = ((y0 as usize + dy) * src_l + x0 as usize) * 4;
        let d_off = dy * row_bytes;
        for (dp, sp) in dst_raw[d_off..d_off + row_bytes]
            .chunks_exact_mut(4)
            .zip(src_raw[s_off..s_off + row_bytes].chunks_exact(4))
        {
            let al = sp[3];
            if al == 0 {
                dp.copy_from_slice(&[0, 0, 0, 0]);
            } else if al == 255 {
                dp.copy_from_slice(sp);
            } else {
                let af = al as u16;
                dp[0] = ((sp[0] as u16 * af + 127) / 255) as u8;
                dp[1] = ((sp[1] as u16 * af + 127) / 255) as u8;
                dp[2] = ((sp[2] as u16 * af + 127) / 255) as u8;
                dp[3] = al;
            }
        }
    }
    pm
}

fn redimensionar_premultiplicado_recorte(
    src: &RgbaImage,
    x0: u32,
    y0: u32,
    cw: u32,
    ch: u32,
    nw: u32,
    nh: u32,
) -> RgbaImage {
    let pm = premultiplicar_recorte(src, x0, y0, cw, ch);
    let filtro = if nw < cw || nh < ch {
        FilterType::Lanczos3
    } else {
        FilterType::CatmullRom
    };
    imageops::resize(&pm, nw, nh, filtro)
}

fn despremultiplicar(mut out: RgbaImage) -> RgbaImage {
    for p in out.as_mut().chunks_exact_mut(4) {
        let a = p[3];
        if a < 12 {
            p.copy_from_slice(&[0, 0, 0, 0]);
        } else if a < 255 {
            let af = a as u32;
            p[0] = (((p[0] as u32 * 255 + af / 2) / af).min(255)) as u8;
            p[1] = (((p[1] as u32 * 255 + af / 2) / af).min(255)) as u8;
            p[2] = (((p[2] as u32 * 255 + af / 2) / af).min(255)) as u8;
        }
    }
    out
}

fn premultiplicado_para_quadro(pm: &RgbaImage) -> Quadro {
    let raw = pm.as_raw();
    let mut bgra = vec![0u8; raw.len()];
    for (dst, src) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(4)) {
        let a = src[3];
        if a < 12 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = a;
        }
    }
    Quadro { largura: pm.width(), altura: pm.height(), bgra }
}

/// Redimensionamento nítido: `Nearest` para pixel art puro; `Lanczos3`/`CatmullRom` sobre alfa
/// pré-multiplicado para arte HD (evita halos escuros e limpa ruído de borda).
pub fn redimensionar_nitido(src: &RgbaImage, nw: u32, nh: u32, pixel_art: bool) -> RgbaImage {
    let nw = nw.max(1);
    let nh = nh.max(1);
    if (src.width(), src.height()) == (nw, nh) {
        return src.clone();
    }
    if pixel_art {
        return imageops::resize(src, nw, nh, FilterType::Nearest);
    }
    let out = redimensionar_premultiplicado_recorte(src, 0, 0, src.width(), src.height(), nw, nh);
    despremultiplicar(out)
}

/// Extrai, normaliza para o porte do `duo` e redimensiona para `(dst_l, dst_a)` em um único passo
/// (evitando dupla reamostragem).
pub fn extrair_celula_normalizada(
    img: &RgbaImage,
    col: u32,
    linha: u32,
    fator_duo: Option<f32>,
    dst_l: u32,
    dst_a: u32,
    pixel_art: bool,
) -> RgbaImage {
    let dst_l = dst_l.max(1);
    let dst_a = dst_a.max(1);
    let x0 = col * CELULA_L;
    let y0 = linha * CELULA_A;
    if x0 + CELULA_L > img.width() || y0 + CELULA_A > img.height() {
        return RgbaImage::new(dst_l, dst_a);
    }
    let Some(f) = fator_duo else {
        if (CELULA_L, CELULA_A) == (dst_l, dst_a) {
            return imageops::crop_imm(img, x0, y0, CELULA_L, CELULA_A).to_image();
        }
        if pixel_art {
            let sub = imageops::crop_imm(img, x0, y0, CELULA_L, CELULA_A);
            return imageops::resize(&*sub, dst_l, dst_a, FilterType::Nearest);
        }
        return despremultiplicar(redimensionar_premultiplicado_recorte(img, x0, y0, CELULA_L, CELULA_A, dst_l, dst_a));
    };
    let mut out = RgbaImage::new(dst_l, dst_a);
    let Some((l, t, r, b)) = bbox_opaco_celula(img, col, linha) else {
        return out;
    };
    let bw = (r - l + 1) as f32;
    let bh = (b - t + 1) as f32;
    let fc = f.min(190.0 / bw).min(204.0 / bh);
    let sx = dst_l as f32 / CELULA_L as f32;
    let sy = dst_a as f32 / CELULA_A as f32;
    let nw = ((bw * fc * sx).round() as u32).clamp(1, dst_l);
    let nh = ((bh * fc * sy).round() as u32).clamp(1, dst_a);
    let recorte = imageops::crop_imm(img, x0 + l, y0 + t, r - l + 1, b - t + 1).to_image();
    let redim = redimensionar_nitido(&recorte, nw, nh, pixel_art);
    let dx = (dst_l - nw) / 2;
    let dy = if linha == 4 && (1..=3).contains(&col) {
        ((t as f32 * fc * sy).round() as u32).min(dst_a - nh)
    } else {
        let pe = (DUO_PE_Y as f32 * sy).round() as u32;
        pe.saturating_sub(nh).min(dst_a - nh)
    };
    imageops::replace(&mut out, &redim, dx as i64, dy as i64);
    out
}

/// Primeiro quadro parado normalizado em resolução física `(dst_l, dst_a)` para a galeria.
pub fn primeiro_quadro_nitido(img: &RgbaImage, dst_l: u32, dst_a: u32) -> RgbaImage {
    let pixel_art = eh_pixel_art(img);
    if img.width() >= CELULA_L && img.height() >= CELULA_A {
        let fator_duo = fator_escala_duo(img);
        extrair_celula_normalizada(img, 0, 0, fator_duo, dst_l, dst_a, pixel_art)
    } else {
        redimensionar_nitido(img, dst_l, dst_a, pixel_art)
    }
}

#[cfg(test)]
fn normalizar_folha_duo(img: &RgbaImage) -> Cow<'_, RgbaImage> {
    let Some(f) = fator_escala_duo(img) else {
        return Cow::Borrowed(img);
    };
    let pixel_art = eh_pixel_art(img);
    let linhas_total = img.height() / CELULA_A;
    let mut out = RgbaImage::new(img.width(), img.height());
    for linha in 0..linhas_total {
        for col in 0..COLUNAS_FOLHA {
            let cel = extrair_celula_normalizada(img, col, linha, Some(f), CELULA_L, CELULA_A, pixel_art);
            imageops::replace(&mut out, &cel, (col * CELULA_L) as i64, (linha * CELULA_A) as i64);
        }
    }
    Cow::Owned(out)
}

impl Atlas {
    pub fn de_imagem(img: &RgbaImage, escala: f32) -> Result<Atlas, String> {
        validar_folha(img)?;
        let (dst_l, dst_a) = dimensoes_escaladas(escala);
        let fator_duo = fator_escala_duo(img);
        let pixel_art = eh_pixel_art(img);
        let quadro_de = |col: u32, linha: u32| {
            if escala == 1.0 && fator_duo.is_none() {
                extrair_quadro(img, col * CELULA_L, linha * CELULA_A, CELULA_L, CELULA_A)
            } else {
                para_quadro(&extrair_celula_normalizada(img, col, linha, fator_duo, dst_l, dst_a, pixel_art))
            }
        };
        let linhas = QUADROS_POR_LINHA
            .iter()
            .enumerate()
            .map(|(linha, &n)| {
                if linha == Anim::Falhar as usize {
                    Vec::new()
                } else {
                    (0..n as u32).map(|col| quadro_de(col, linha as u32)).collect()
                }
            })
            .collect();
        let olhar = if img.height() >= ALTURA_V2 {
            (9..11)
                .flat_map(|linha| (0..COLUNAS_FOLHA).map(move |col| quadro_de(col, linha)))
                .collect()
        } else {
            Vec::new()
        };
        let celebracao = if img.height() == ALTURA_V2_CELEBRAR {
            (0..COLUNAS_FOLHA)
                .map(|col| quadro_de(col, 11))
                .filter(quadro_tem_pixels)
                .collect()
        } else {
            Vec::new()
        };
        Ok(Atlas { linhas, olhar, celebracao })
    }

    pub fn quadro(&self, anim: Anim, indice: usize) -> &Quadro {
        match anim {
            Anim::Olhar if !self.olhar.is_empty() => &self.olhar[indice % self.olhar.len()],
            Anim::Celebrar if !self.celebracao.is_empty() => &self.celebracao[indice % self.celebracao.len()],
            _ => {
                let linha = self
                    .linhas
                    .get(anim as usize)
                    .filter(|l| !l.is_empty())
                    .unwrap_or(&self.linhas[Anim::Pular as usize]);
                &linha[indice % linha.len()]
            }
        }
    }

    pub fn tem_olhar(&self) -> bool {
        self.olhar.len() == 16
    }

    pub fn quadro_olhar(&self, setor: usize) -> Option<&Quadro> {
        self.olhar.get(setor)
    }

    pub fn quadros_celebracao(&self) -> &[Quadro] {
        &self.celebracao
    }

    pub fn bytes_em_memoria(&self) -> usize {
        self.linhas
            .iter()
            .flat_map(|l| l.iter())
            .chain(self.olhar.iter())
            .chain(self.celebracao.iter())
            .map(|q| q.bgra.len())
            .sum()
    }
}

/// Recorta a célula (`col`, `linha`) da grade 192×208 e redimensiona com o filtro apropriado (`Nearest` para
/// pixel art puro ou `Lanczos3`/`CatmullRom` pré-multiplicado para arte HD).
pub fn celula_com_filtro(img: &RgbaImage, col: u32, linha: u32, escala: f32, pixel_art: bool) -> Quadro {
    let x0 = col * CELULA_L;
    let y0 = linha * CELULA_A;
    if escala == 1.0 {
        return extrair_quadro(img, x0, y0, CELULA_L, CELULA_A);
    }
    let (destino_l, destino_a) = dimensoes_escaladas(escala);
    if (CELULA_L, CELULA_A) == (destino_l, destino_a) {
        return extrair_quadro(img, x0, y0, CELULA_L, CELULA_A);
    }
    if pixel_art {
        let sub = imageops::crop_imm(img, x0, y0, CELULA_L, CELULA_A);
        let redim = imageops::resize(&*sub, destino_l, destino_a, FilterType::Nearest);
        return para_quadro(&redim);
    }
    let pm = redimensionar_premultiplicado_recorte(img, x0, y0, CELULA_L, CELULA_A, destino_l, destino_a);
    premultiplicado_para_quadro(&pm)
}

#[cfg(test)]
pub fn celula(img: &RgbaImage, col: u32, linha: u32, escala: f32) -> Quadro {
    celula_com_filtro(img, col, linha, escala, eh_pixel_art(img))
}

fn extrair_quadro(img: &RgbaImage, x0: u32, y0: u32, l: u32, a: u32) -> Quadro {
    let mut bgra = vec![0u8; (l * a * 4) as usize];
    let src_l = img.width() as usize;
    let src_raw = img.as_raw();
    let row_bytes = (l as usize) * 4;
    for dy in 0..a as usize {
        let s_off = ((y0 as usize + dy) * src_l + x0 as usize) * 4;
        let d_off = dy * row_bytes;
        for (dst, sp) in bgra[d_off..d_off + row_bytes]
            .chunks_exact_mut(4)
            .zip(src_raw[s_off..s_off + row_bytes].chunks_exact(4))
        {
            let al = sp[3];
            if al == 0 {
                dst.copy_from_slice(&[0, 0, 0, 0]);
            } else if al == 255 {
                dst.copy_from_slice(&[sp[2], sp[1], sp[0], 255]);
            } else {
                let af = al as u16;
                dst[0] = ((sp[2] as u16 * af + 127) / 255) as u8;
                dst[1] = ((sp[1] as u16 * af + 127) / 255) as u8;
                dst[2] = ((sp[0] as u16 * af + 127) / 255) as u8;
                dst[3] = al;
            }
        }
    }
    Quadro { largura: l, altura: a, bgra }
}

fn para_quadro(img: &RgbaImage) -> Quadro {
    let raw = img.as_raw();
    let mut bgra = vec![0u8; raw.len()];
    for (dst, sp) in bgra.chunks_exact_mut(4).zip(raw.chunks_exact(4)) {
        let a = sp[3];
        if a == 0 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst.copy_from_slice(&[sp[2], sp[1], sp[0], 255]);
        } else {
            let af = a as u16;
            dst[0] = ((sp[2] as u16 * af + 127) / 255) as u8;
            dst[1] = ((sp[1] as u16 * af + 127) / 255) as u8;
            dst[2] = ((sp[0] as u16 * af + 127) / 255) as u8;
            dst[3] = a;
        }
    }
    Quadro { largura: img.width(), altura: img.height(), bgra }
}

#[derive(Deserialize)]
struct PetJson {
    #[serde(rename = "spritesheetPath", alias = "spriteSheetPath")]
    spritesheet_path: String,
}

/// Verdadeiro para nomes reservados de dispositivos DOS no Windows (com ou sem extensão).
pub fn eh_nome_dos_reservado(nome: &str) -> bool {
    let base = nome.split('.').next().unwrap_or(nome).trim_end_matches(' ');
    if base.is_empty() {
        return false;
    }
    let upper = base.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_bytes(),
            [b'C', b'O', b'M', d @ b'1'..=b'9'] | [b'L', b'P', b'T', d @ b'1'..=b'9'] if d.is_ascii_digit()
        )
}

/// `nome` só vale como nome simples de arquivo dentro de `pasta` (sem subpasta, travessia, ADS ou dispositivo DOS).
pub fn arquivo_na_pasta(pasta: &Path, nome: &str) -> Option<PathBuf> {
    if nome.is_empty()
        || nome.contains(':')
        || nome.contains('/')
        || nome.contains('\\')
        || nome.ends_with(' ')
        || nome.ends_with('.')
        || nome.bytes().any(|b| b < 0x20 || b == 0x7f)
        || eh_nome_dos_reservado(nome)
    {
        return None;
    }
    let relativo = Path::new(nome);
    let simples = relativo.components().count() == 1 && matches!(relativo.components().next(), Some(Component::Normal(_)));
    simples.then(|| pasta.join(relativo))
}

fn caminho_folha(pasta: &Path) -> Result<PathBuf, String> {
    let texto = std::fs::read_to_string(pasta.join("pet.json"))
        .map_err(|e| format!("{}: pet.json ilegível: {e}", pasta.display()))?;
    let pet: PetJson = serde_json::from_str(texto.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{}: pet.json inválido: {e}", pasta.display()))?;
    arquivo_na_pasta(pasta, &pet.spritesheet_path)
        .ok_or_else(|| format!("{}: spritesheetPath inválido: {}", pasta.display(), pet.spritesheet_path))
}

fn mtime(caminho: &Path) -> Option<SystemTime> {
    std::fs::metadata(caminho).and_then(|m| m.modified()).ok()
}

fn ler_cache_escalado(cache_dir: &Path, pet_nome: &str, fonte: &Path, dst_l: u32, dst_a: u32) -> Option<RgbaImage> {
    let fonte_mtime = mtime(fonte)?;
    let candidatos = [
        cache_dir.join(format!("{pet_nome}_hd_{dst_l}x{dst_a}.webp")),
        cache_dir.join(format!("{pet_nome}_hd_{dst_l}x{dst_a}.png")),
    ];
    for cand in candidatos {
        let Some(cache_mtime) = mtime(&cand) else { continue };
        if cache_mtime < fonte_mtime {
            continue;
        }
        let Ok((w, h)) = ler_dimensoes_imagem(&cand, COLUNAS_FOLHA * dst_l, LINHAS_V2_CELEBRAR * dst_a) else {
            continue;
        };
        if w != COLUNAS_FOLHA * dst_l
            || (h != LINHAS_V1 * dst_a && h != LINHAS_V2 * dst_a && h != LINHAS_V2_CELEBRAR * dst_a)
        {
            continue;
        }
        let Ok(img) = abrir_imagem_segura(&cand, COLUNAS_FOLHA * dst_l, LINHAS_V2_CELEBRAR * dst_a) else {
            continue;
        };
        return Some(img);
    }
    None
}

fn salvar_atomico<F>(destino: &Path, ext_tmp: &str, gravar: F) -> Result<(), String>
where
    F: FnOnce(&mut BufWriter<std::fs::File>) -> Result<(), String>,
{
    let tmp = destino.with_extension(ext_tmp);
    let resultado = (|| -> Result<(), String> {
        let arquivo = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut escritor = BufWriter::new(arquivo);
        gravar(&mut escritor)?;
        escritor.flush().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = resultado {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, destino).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

fn salvar_cache_escalado(cache_dir: &Path, pet_nome: &str, dst_l: u32, dst_a: u32, folha: &RgbaImage) {
    if let Err(e) = std::fs::create_dir_all(cache_dir) {
        crate::log::registrar(&format!("cache de atlas {pet_nome}: não criou diretório: {e}"));
        return;
    }
    let webp = cache_dir.join(format!("{pet_nome}_hd_{dst_l}x{dst_a}.webp"));
    let salvou_webp = salvar_atomico(&webp, "webp.tmp", |w| {
        WebPEncoder::new_lossless(w)
            .write_image(folha.as_raw(), folha.width(), folha.height(), ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())
    });
    if salvou_webp.is_ok() {
        return;
    }
    let png = cache_dir.join(format!("{pet_nome}_hd_{dst_l}x{dst_a}.png"));
    if let Err(e) = salvar_atomico(&png, "png.tmp", |w| {
        PngEncoder::new(w)
            .write_image(folha.as_raw(), folha.width(), folha.height(), ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())
    }) {
        crate::log::registrar(&format!("cache de atlas {pet_nome} não foi gravado: {e}"));
    }
}

fn abrir_folha_validada(pasta: &Path, caminho: &Path) -> Result<RgbaImage, String> {
    let (w, h) = ler_dimensoes_imagem(caminho, MAX_LADO_IMAGEM_SEGURO, MAX_LADO_IMAGEM_SEGURO)
        .map_err(|e| format!("{}: folha ilegível: {e}", pasta.display()))?;
    validar_dimensoes_folha(w, h).map_err(|e| format!("{}: {e}", pasta.display()))?;
    abrir_imagem_segura(caminho, LARGURA_FOLHA, ALTURA_V2_CELEBRAR)
        .map_err(|e| format!("{}: folha ilegível: {e}", pasta.display()))
}

/// Lê `pet.json` e a folha da pasta. O caminho da folha precisa ser um nome simples dentro da pasta.
pub fn carregar(pasta: &Path, escala: f32) -> Result<Atlas, String> {
    let caminho = caminho_folha(pasta)?;
    let img = abrir_folha_validada(pasta, &caminho)?;
    Atlas::de_imagem(&img, escala).map_err(|e| format!("{}: {e}", pasta.display()))
}

/// Carrega o atlas usando cache escalado em disco (`<pet>_hd_<l>x<a>.webp`, ou `.png` como reserva),
/// inclusive em `escala == 1.0` (evita redecodificar/reamostrar Duo em cada boot).
pub fn carregar_com_cache(pasta: &Path, cache_dir: &Path, escala: f32) -> Result<Atlas, String> {
    let fonte = caminho_folha(pasta)?;
    let Some(pet_nome) = pasta.file_name().and_then(|n| n.to_str()) else {
        return carregar(pasta, escala);
    };
    let (dst_l, dst_a) = dimensoes_escaladas(escala);
    if let Some(cache_img) = ler_cache_escalado(cache_dir, pet_nome, &fonte, dst_l, dst_a) {
        let linhas = QUADROS_POR_LINHA
            .iter()
            .enumerate()
            .map(|(linha, &n)| {
                if linha == Anim::Falhar as usize {
                    Vec::new()
                } else {
                    (0..n as u32)
                        .map(|col| extrair_quadro(&cache_img, col * dst_l, linha as u32 * dst_a, dst_l, dst_a))
                        .collect()
                }
            })
            .collect();
        let cache_ref = &cache_img;
        let olhar = if cache_ref.height() >= LINHAS_V2 * dst_a {
            (9..11)
                .flat_map(|linha| {
                    (0..COLUNAS_FOLHA).map(move |col| extrair_quadro(cache_ref, col * dst_l, linha * dst_a, dst_l, dst_a))
                })
                .collect()
        } else {
            Vec::new()
        };
        let celebracao = if cache_img.height() >= LINHAS_V2_CELEBRAR * dst_a {
            (0..COLUNAS_FOLHA)
                .map(|col| extrair_quadro(&cache_img, col * dst_l, 11 * dst_a, dst_l, dst_a))
                .filter(quadro_tem_pixels)
                .collect()
        } else {
            Vec::new()
        };
        return Ok(Atlas { linhas, olhar, celebracao });
    }
    let img = abrir_folha_validada(pasta, &fonte)?;
    let fator_duo = fator_escala_duo(&img);
    let pixel_art = eh_pixel_art(&img);
    let linhas_total = img.height() / CELULA_A;
    let mut folha_cache = RgbaImage::new(COLUNAS_FOLHA * dst_l, linhas_total * dst_a);
    let mut escalar_e_colar = |col: u32, linha: u32| -> Quadro {
        let reduzida = extrair_celula_normalizada(&img, col, linha, fator_duo, dst_l, dst_a, pixel_art);
        imageops::replace(&mut folha_cache, &reduzida, (col * dst_l) as i64, (linha * dst_a) as i64);
        para_quadro(&reduzida)
    };
    let mut linhas = Vec::with_capacity(QUADROS_POR_LINHA.len());
    for (linha, &n) in QUADROS_POR_LINHA.iter().enumerate() {
        if linha == Anim::Falhar as usize {
            linhas.push(Vec::new());
        } else {
            let mut quadros = Vec::with_capacity(n);
            for col in 0..n as u32 {
                quadros.push(escalar_e_colar(col, linha as u32));
            }
            linhas.push(quadros);
        }
    }
    let olhar = if linhas_total >= LINHAS_V2 {
        let mut v = Vec::with_capacity(16);
        for linha in 9..11 {
            for col in 0..COLUNAS_FOLHA {
                v.push(escalar_e_colar(col, linha));
            }
        }
        v
    } else {
        Vec::new()
    };
    let celebracao = if linhas_total >= LINHAS_V2_CELEBRAR {
        let mut v = Vec::new();
        for col in 0..COLUNAS_FOLHA {
            let q = escalar_e_colar(col, 11);
            if quadro_tem_pixels(&q) {
                v.push(q);
            }
        }
        v
    } else {
        Vec::new()
    };
    salvar_cache_escalado(cache_dir, pet_nome, dst_l, dst_a, &folha_cache);
    Ok(Atlas { linhas, olhar, celebracao })
}

/// Extrai apenas os quadros de uma animação (ex.: os 4 quadros de `Anim::Acenar`), aproveitando o cache escalado
/// se existir e estiver válido.
pub fn carregar_linha(pasta: &Path, cache_dir: Option<&Path>, anim: Anim, escala: f32) -> Result<Vec<Quadro>, String> {
    let linha = anim as usize;
    let Some(&n) = QUADROS_POR_LINHA.get(linha) else {
        return Err(format!("{}: animação {anim:?} fora da folha padrão", pasta.display()));
    };
    let fonte = caminho_folha(pasta)?;
    let (dst_l, dst_a) = dimensoes_escaladas(escala);
    if linha != Anim::Falhar as usize {
        if let (Some(cdir), Some(pet_nome)) = (cache_dir, pasta.file_name().and_then(|s| s.to_str())) {
            if let Some(cache_img) = ler_cache_escalado(cdir, pet_nome, &fonte, dst_l, dst_a) {
                return Ok((0..n as u32)
                    .map(|col| extrair_quadro(&cache_img, col * dst_l, linha as u32 * dst_a, dst_l, dst_a))
                    .collect());
            }
        }
    }
    let img = abrir_folha_validada(pasta, &fonte)?;
    let fator_duo = fator_escala_duo(&img);
    let pixel_art = eh_pixel_art(&img);
    Ok((0..n as u32)
        .map(|col| para_quadro(&extrair_celula_normalizada(&img, col, linha as u32, fator_duo, dst_l, dst_a, pixel_art)))
        .collect())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;
    use image::Rgba;

    /// Cada célula tem uma cor única: R = linha*10, G = coluna*10, B = 100.
    fn folha(altura: u32) -> RgbaImage {
        RgbaImage::from_fn(1536, altura, |x, y| {
            Rgba([(y / CELULA_A) as u8 * 10, (x / CELULA_L) as u8 * 10, 100, 255])
        })
    }

    #[test]
    fn recorta_a_celula_certa_em_bgra() {
        let a = Atlas::de_imagem(&folha(1872), 1.0).unwrap();
        let q = a.quadro(Anim::Pular, 2);
        assert_eq!((q.largura, q.altura), (192, 208));
        assert_eq!(&q.bgra[0..4], &[100, 20, 40, 255]);
    }

    #[test]
    fn aceita_v2_e_reduz_pela_escala() {
        let a = Atlas::de_imagem(&folha(2288), 0.5).unwrap();
        let q = a.quadro(Anim::Revisar, 0);
        assert_eq!((q.largura, q.altura), (96, 104));
        assert_eq!(&q.bgra[0..4], &[100, 0, 80, 255]);
    }

    #[test]
    fn indice_da_volta_no_fim_da_linha() {
        let a = Atlas::de_imagem(&folha(1872), 1.0).unwrap();
        assert_eq!(a.quadro(Anim::Acenar, 4).bgra, a.quadro(Anim::Acenar, 0).bgra);
    }

    #[test]
    fn dancar_sem_danca_carregada_mostra_o_pulo() {
        let a = Atlas::de_imagem(&folha(1872), 1.0).unwrap();
        assert_eq!(a.quadro(Anim::Dancar, 1).bgra, a.quadro(Anim::Pular, 1).bgra);
    }

    #[test]
    fn pre_multiplica_o_alfa() {
        let mut img = folha(1872);
        img.put_pixel(0, 0, Rgba([255, 0, 0, 128]));
        let a = Atlas::de_imagem(&img, 1.0).unwrap();
        assert_eq!(&a.quadro(Anim::Parado, 0).bgra[0..4], &[0, 0, 128, 128]);
    }

    #[test]
    fn rejeita_folha_de_tamanho_errado() {
        assert!(Atlas::de_imagem(&RgbaImage::new(1536, 1000), 1.0).is_err());
    }

    #[test]
    fn carrega_pasta_de_pet() {
        let p = pasta_temp("atlas-ok");
        folha(1872).save(p.join("folha.png")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"x","spritesheetPath":"folha.png"}"#).unwrap();
        assert!(carregar(&p, 0.5).is_ok());
    }

    #[test]
    fn recusa_caminho_de_folha_fora_da_pasta() {
        let p = pasta_temp("atlas-travessia");
        std::fs::write(p.join("pet.json"), r#"{"spritesheetPath":"../fora.png"}"#).unwrap();
        let erro = carregar(&p, 0.5).err().unwrap();
        assert!(erro.contains("inválido"), "{erro}");
    }

    #[test]
    fn falhar_usa_zero_bytes_e_cai_no_pulo() {
        let a = Atlas::de_imagem(&folha(1872), 1.0).unwrap();
        assert!(a.linhas[Anim::Falhar as usize].is_empty());
        assert_eq!(a.quadro(Anim::Falhar, 2).bgra, a.quadro(Anim::Pular, 2).bgra);
        assert_eq!(a.bytes_em_memoria(), 49 * (CELULA_L * CELULA_A * 4) as usize);
    }

    #[test]
    fn bytes_em_memoria_soma_todos_os_quadros() {
        let a = Atlas::de_imagem(&folha(1872), 0.5).unwrap();
        assert_eq!(a.bytes_em_memoria(), 49 * 96 * 104 * 4);
    }

    #[test]
    fn carregar_com_cache_cria_acerta_invalida_e_recupera() {
        let raiz = pasta_temp("atlas-cache");
        let pet = raiz.join("demo-bot");
        let cache = raiz.join("cache");
        std::fs::create_dir_all(&pet).unwrap();
        let fonte = pet.join("folha.png");
        folha(1872).save(&fonte).unwrap();
        std::fs::write(pet.join("pet.json"), r#"{"id":"demo-bot","spritesheetPath":"folha.png"}"#).unwrap();

        let direto = carregar(&pet, 0.5).unwrap();
        let a1 = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        let arq_cache = [cache.join("demo-bot_hd_96x104.webp"), cache.join("demo-bot_hd_96x104.png")]
            .into_iter()
            .find(|c| c.is_file())
            .expect("cache escalado deve existir");

        let anims = [
            Anim::Parado,
            Anim::AndarDireita,
            Anim::AndarEsquerda,
            Anim::Acenar,
            Anim::Pular,
            Anim::Esperar,
            Anim::Trabalhar,
            Anim::Revisar,
        ];
        for anim in anims {
            assert_eq!(a1.quadro(anim, 0).bgra, direto.quadro(anim, 0).bgra);
        }
        assert_eq!(a1.bytes_em_memoria(), direto.bytes_em_memoria());

        // Acerto de cache
        let a2 = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        for anim in anims {
            assert_eq!(a2.quadro(anim, 0).bgra, direto.quadro(anim, 0).bgra);
        }

        // Recuperação de cache corrompido
        std::fs::write(&arq_cache, b"arquivo corrompido").unwrap();
        let a_rec = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        assert_eq!(a_rec.quadro(Anim::Parado, 0).bgra, direto.quadro(Anim::Parado, 0).bgra);
        assert!(image::open(&arq_cache).is_ok(), "cache corrompido deve ser regravado");

        // Invalidação quando a fonte fica mais nova que o cache
        RgbaImage::from_pixel(1536, 1872, Rgba([7, 8, 9, 255])).save(&fonte).unwrap();
        let passado = SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&arq_cache).unwrap().set_modified(passado).unwrap();
        let a3 = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        assert_eq!(&a3.quadro(Anim::Parado, 0).bgra[0..4], &[9, 8, 7, 255]);
    }

    #[test]
    fn carregar_linha_devolve_quatro_quadros_de_aceno_iguais_ao_atlas() {
        let raiz = pasta_temp("atlas-linha");
        let pet = raiz.join("demo-bot");
        let cache = raiz.join("cache");
        std::fs::create_dir_all(&pet).unwrap();
        folha(1872).save(pet.join("folha.png")).unwrap();
        std::fs::write(pet.join("pet.json"), r#"{"id":"demo-bot","spritesheetPath":"folha.png"}"#).unwrap();

        let completo = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        let sem_cache = carregar_linha(&pet, None, Anim::Acenar, 0.5).unwrap();
        let com_cache = carregar_linha(&pet, Some(&cache), Anim::Acenar, 0.5).unwrap();
        assert_eq!(sem_cache.len(), 4);
        assert_eq!(com_cache.len(), 4);
        for i in 0..4 {
            let esperado = completo.quadro(Anim::Acenar, i);
            assert_eq!((sem_cache[i].largura, sem_cache[i].altura), (esperado.largura, esperado.altura));
            assert_eq!(sem_cache[i].bgra, esperado.bgra);
            assert_eq!((com_cache[i].largura, com_cache[i].altura), (esperado.largura, esperado.altura));
            assert_eq!(com_cache[i].bgra, esperado.bgra);
        }
    }

    #[test]
    fn v2_carrega_16_poses_de_olhar_e_preserva_no_cache() {
        let raiz = pasta_temp("atlas-v2-olhar");
        let pet = raiz.join("hero");
        let cache = raiz.join("cache");
        std::fs::create_dir_all(&pet).unwrap();
        folha(ALTURA_V2).save(pet.join("folha.png")).unwrap();
        std::fs::write(pet.join("pet.json"), r#"{"spritesheetPath":"folha.png"}"#).unwrap();

        let a1 = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        assert!(a1.tem_olhar());
        assert_eq!(a1.quadro_olhar(0).unwrap().bgra[2], 90);
        assert_eq!(a1.quadro_olhar(15).unwrap().bgra[2], 100);
        assert_eq!(a1.quadro_olhar(15).unwrap().bgra[1], 70);
        assert!(a1.quadros_celebracao().is_empty());

        let a2 = carregar_com_cache(&pet, &cache, 0.5).unwrap();
        assert!(a2.tem_olhar());
        assert_eq!(a2.quadro_olhar(15).unwrap().bgra, a1.quadro_olhar(15).unwrap().bgra);
    }

    #[test]
    fn v2_com_linha_11_carrega_apenas_quadros_nao_vazios_de_celebracao() {
        let mut img = RgbaImage::from_pixel(1536, ALTURA_V2_CELEBRAR, Rgba([0, 0, 0, 0]));
        for y in 0..ALTURA_V2 {
            for x in 0..1536 {
                img.put_pixel(x, y, Rgba([(y / CELULA_A) as u8 * 10, (x / CELULA_L) as u8 * 10, 100, 255]));
            }
        }
        // Preenche só as 3 primeiras células da linha 11
        for col in 0..3 {
            img.put_pixel(col * CELULA_L + 10, 11 * CELULA_A + 10, Rgba([200, col as u8 * 30, 50, 255]));
        }
        let a = Atlas::de_imagem(&img, 1.0).unwrap();
        assert!(a.tem_olhar());
        assert_eq!(a.quadros_celebracao().len(), 3);
        assert_eq!(a.quadro(Anim::Celebrar, 1).bgra, a.quadros_celebracao()[1].bgra);
    }

    #[test]
    fn duracoes_e_quadro_no_tempo_seguem_tabela_v2() {
        assert_eq!(duracoes_ms(Anim::Parado), &[480, 220, 220, 260, 260, 520]);
        assert_eq!(quadro_no_tempo(Anim::Parado, 0.0), (0, 480));
        assert_eq!(quadro_no_tempo(Anim::Parado, 0.48), (1, 220));
        assert_eq!(quadro_no_tempo(Anim::Parado, 0.70), (2, 220));
        assert_eq!(quadro_no_tempo(Anim::Parado, 1.96), (0, 480));
        assert_eq!(quadro_no_tempo(Anim::Acenar, 0.72), (3, 420));
    }

    #[test]
    fn setor_cursor_mapeia_cardeais_e_respeita_histerese() {
        assert_eq!(setor_cursor(0.0, -100.0, 40.0, None), Some(0));
        assert_eq!(setor_cursor(100.0, 0.0, 40.0, None), Some(4));
        assert_eq!(setor_cursor(0.0, 100.0, 40.0, None), Some(8));
        assert_eq!(setor_cursor(-100.0, 0.0, 40.0, None), Some(12));
        // Histerese: raio_morto=40 -> entra >46, sai <34
        assert_eq!(setor_cursor(45.0, 0.0, 40.0, None), None);
        assert_eq!(setor_cursor(47.0, 0.0, 40.0, None), Some(4));
        assert_eq!(setor_cursor(35.0, 0.0, 40.0, Some(4)), Some(4));
        assert_eq!(setor_cursor(33.0, 0.0, 40.0, Some(4)), None);
    }

    #[test]
    fn deslocamento_pe_celula_encontra_y_opaco_mais_baixo() {
        let mut img = RgbaImage::from_pixel(1536, ALTURA_V1, Rgba([0, 0, 0, 0]));
        img.put_pixel(CELULA_L + 20, CELULA_A + 50, Rgba([255, 0, 0, 255]));
        img.put_pixel(CELULA_L + 30, CELULA_A + 190, Rgba([255, 0, 0, 200]));
        assert_eq!(deslocamento_pe_celula(&img, 1, 1), Some(190));
        assert_eq!(deslocamento_pe_celula(&img, 0, 0), None);
    }

    fn folha_com_sprites(w_sprite: u32, h_sprite: u32, y_topo: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(1536, ALTURA_V1, Rgba([0, 0, 0, 0]));
        let x_ini = (CELULA_L - w_sprite) / 2;
        for (lin, &cols) in QUADROS_POR_LINHA.iter().enumerate() {
            for col in 0..cols as u32 {
                for dy in 0..h_sprite {
                    for dx in 0..w_sprite {
                        img.put_pixel(
                            col * CELULA_L + x_ini + dx,
                            lin as u32 * CELULA_A + y_topo + dy,
                            Rgba([40 + lin as u8 * 10, 80 + col as u8 * 10, 200, 255]),
                        );
                    }
                }
            }
        }
        img
    }

    #[test]
    fn normalizacao_duo_escala_sprite_pequeno_para_perto_de_198px() {
        let pequeno = folha_com_sprites(90, 136, 67);
        let norm = normalizar_folha_duo(&pequeno);
        let (_, t, _, b) = bbox_opaco_celula(norm.as_ref(), 0, 0).unwrap();
        let h_norm = b - t + 1;
        assert!(h_norm >= 194 && h_norm <= 200, "h_norm={h_norm}");
        assert_eq!(b, 202, "pé ancorado próximo de y=203");
        // Quadro de pulo no ar (linha 4, col 1..=3) preserva deslocamento proporcional do topo
        let (l4, t4, r4, b4) = bbox_opaco_celula(norm.as_ref(), 1, 4).unwrap();
        assert!(l4 < r4 && b4 < CELULA_A && t4 > 0);
        // Nenhum pixel opaco fora dos limites da célula em nenhuma célula normalizada
        let a = Atlas::de_imagem(&pequeno, 1.0).unwrap();
        let q = a.quadro(Anim::Parado, 0);
        assert_eq!((q.largura, q.altura), (CELULA_L, CELULA_A));
    }

    #[test]
    fn normalizacao_duo_preserva_sprite_182x198_bit_a_bit() {
        let duo = folha_com_sprites(182, 198, 5);
        assert!(matches!(normalizar_folha_duo(&duo), Cow::Borrowed(_)));
        let norm = normalizar_folha_duo(&duo);
        assert_eq!(norm.as_raw(), duo.as_raw());
    }

    #[test]
    fn eh_pixel_art_diferencia_blocos_de_arte_hd_e_redimensionamento_preserva_alfa_limpo() {
        let blocos = folha_com_sprites(96, 120, 40);
        assert!(eh_pixel_art(&blocos));

        let mut arte_hd = RgbaImage::from_pixel(CELULA_L, CELULA_A, Rgba([0, 0, 0, 0]));
        for y in 20..180 {
            for x in 30..160 {
                arte_hd.put_pixel(x, y, Rgba([(x * 2 % 255) as u8, (y * 3 % 255) as u8, ((x + y) % 255) as u8, 255]));
            }
        }
        assert!(!eh_pixel_art(&arte_hd));

        let reduzida = redimensionar_nitido(&arte_hd, 120, 130, false);
        assert_eq!(reduzida.dimensions(), (120, 130));
        assert_eq!(reduzida.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(reduzida.get_pixel(60, 65).0[3], 255);

        let q = celula(&arte_hd, 0, 0, 0.5);
        assert_eq!((q.largura, q.altura), (96, 104));
    }

    #[test]
    fn arquivo_na_pasta_bloqueia_ads_controle_espaco_ponto_e_dos_reservado() {
        let pasta = Path::new("pets");
        assert!(arquivo_na_pasta(pasta, "sheet.webp").is_some());
        for ruim in [
            "",
            "sheet.webp:evil",
            "C:sheet.webp",
            "sub/sheet.webp",
            "sub\\sheet.webp",
            "sheet.webp ",
            "sheet.webp.",
            "sheet\x01.webp",
            "CON",
            "con.webp",
            "PRN.png",
            "aux",
            "NUL.json",
            "COM1",
            "com9.webp",
            "LPT1.png",
        ] {
            assert!(arquivo_na_pasta(pasta, ruim).is_none(), "deveria recusar '{ruim}'");
        }
    }

    #[test]
    fn caminho_folha_aceita_bom_e_alias_spritesheetpath() {
        let p = pasta_temp("atlas-bom-alias");
        folha(1872).save(p.join("f.png")).unwrap();
        std::fs::write(p.join("pet.json"), "\u{feff}{\"spriteSheetPath\":\"f.png\"}").unwrap();
        assert!(carregar(&p, 0.5).is_ok());
    }

    #[test]
    fn carregar_com_cache_tambem_grava_e_acerta_em_escala_1_0() {
        let raiz = pasta_temp("atlas-cache-1x");
        let pet = raiz.join("demo-bot");
        let cache = raiz.join("cache");
        std::fs::create_dir_all(&pet).unwrap();
        folha(1872).save(pet.join("folha.png")).unwrap();
        std::fs::write(pet.join("pet.json"), r#"{"id":"demo-bot","spritesheetPath":"folha.png"}"#).unwrap();

        let a1 = carregar_com_cache(&pet, &cache, 1.0).unwrap();
        assert!(cache.join("demo-bot_hd_192x208.webp").is_file() || cache.join("demo-bot_hd_192x208.png").is_file());
        let a2 = carregar_com_cache(&pet, &cache, 1.0).unwrap();
        assert_eq!(a1.quadro(Anim::Parado, 0).bgra, a2.quadro(Anim::Parado, 0).bgra);
    }

    #[test]
    fn ler_dimensoes_rejeita_cabecalho_gigante_cwe_409() {
        let p = pasta_temp("atlas-bomb");
        let img_path = p.join("bomba.png");
        // PNG mínimo válido só com assinatura + IHDR declarando 100_000 x 100_000 (sem IDAT).
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let crc = crc32fast::hash(&ihdr);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc.to_be_bytes());
        // Chunk IDAT mínimo + IEND para o parser PNG aceitar o cabeçalho sem EOF antes de into_dimensions().
        let idat = b"IDAT\x78\x9c\x03\x00\x00\x00\x00\x01";
        png.extend_from_slice(&8u32.to_be_bytes());
        png.extend_from_slice(idat);
        png.extend_from_slice(&crc32fast::hash(idat).to_be_bytes());
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&crc32fast::hash(b"IEND").to_be_bytes());
        std::fs::write(&img_path, png).unwrap();

        let err = abrir_imagem_segura(&img_path, MAX_LADO_IMAGEM_SEGURO, MAX_LADO_IMAGEM_SEGURO).unwrap_err();
        assert!(err.contains("100000x100000"), "{err}");
    }
}
