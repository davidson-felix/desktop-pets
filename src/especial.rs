//! Special per-entity animations (dance, celebration, and custom action poses) outside the standard sprite sheet.
//! Declared in `pet.json` (`"engine": {"danca": {...}}` or `"celebration": {...}`),
//! or auto-detected via `celebration.webp`, and loaded lazily from disk only when played.
use crate::atlas::{self, celula_com_filtro, Quadro, CELULA_A, CELULA_L};
use serde::Deserialize;
use std::path::Path;

const COLUNAS: u32 = 8;
const LARGURA_FOLHA: u32 = 1536;
const QUADROS_MAX: u32 = 256;
const MAX_ALTURA_FOLHA: u32 = (QUADROS_MAX / COLUNAS) * CELULA_A;
const FPS_MIN: f32 = 1.0;
const FPS_MAX: f32 = 30.0;
const FPS_CELEBRACAO_PADRAO: f32 = 12.0;
const ALFA_VISIVEL: u8 = 16;

/// O que o `pet.json` diz sobre a dança/celebração: suficiente para decidir o gatilho sem abrir a folha.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct InfoDanca {
    pub arquivo: String,
    pub quadros: u32,
    pub fps: f32,
}

impl InfoDanca {
    pub fn duracao_s(&self) -> f32 {
        self.quadros as f32 / self.fps
    }
}

#[derive(Deserialize)]
struct PetJson {
    engine: Option<Extras>,
    celebration: Option<CelebrationJson>,
}

#[derive(Deserialize)]
struct Extras {
    danca: Option<InfoDanca>,
}

#[derive(Deserialize)]
struct CelebrationJson {
    #[serde(alias = "spritesheetPath", alias = "spriteSheetPath")]
    arquivo: Option<String>,
    #[serde(alias = "frames")]
    quadros: Option<u32>,
    fps: Option<f32>,
    #[serde(alias = "line")]
    fala: Option<String>,
}

fn ler_pet_json(pasta: &Path) -> Option<PetJson> {
    let texto = std::fs::read_to_string(pasta.join("pet.json")).ok()?;
    serde_json::from_str::<PetJson>(texto.trim_start_matches('\u{feff}')).ok()
}

fn info_valida(quadros: u32, fps: f32) -> bool {
    (1..=QUADROS_MAX).contains(&quadros) && (FPS_MIN..=FPS_MAX).contains(&fps)
}

fn folha_header_valida(caminho: &Path) -> bool {
    match atlas::ler_dimensoes_imagem(caminho, LARGURA_FOLHA, MAX_ALTURA_FOLHA) {
        Ok((w, h)) => w == LARGURA_FOLHA && h >= CELULA_A && h % CELULA_A == 0,
        Err(_) => false,
    }
}

fn celula_nao_vazia(img: &image::RgbaImage, col: u32, linha: u32) -> bool {
    let (x0, y0) = (col * CELULA_L, linha * CELULA_A);
    for y in y0..y0 + CELULA_A {
        for x in x0..x0 + CELULA_L {
            if img.get_pixel(x, y).0[3] >= ALFA_VISIVEL {
                return true;
            }
        }
    }
    false
}

/// `None` quando o pet não tem dança (ou o `pet.json` não declara uma válida).
pub fn info_danca(pasta: &Path) -> Option<InfoDanca> {
    let info = ler_pet_json(pasta)?.engine?.danca?;
    info_valida(info.quadros, info.fps).then_some(info)
}

/// External celebration metadata: tries `"celebration"` in `pet.json`, then `"engine.danca"`,
/// and finally auto-detects `celebration.webp` via header-only inspection.
pub fn info_celebracao(pasta: &Path) -> Option<InfoDanca> {
    if let Some(cel) = ler_pet_json(pasta).and_then(|p| p.celebration) {
        let arquivo = cel.arquivo.or_else(|| {
            pasta.join("celebration.webp").is_file().then(|| "celebration.webp".to_string())
        });
        if let Some(arquivo) = arquivo {
            if let Some(caminho) = atlas::arquivo_na_pasta(pasta, &arquivo) {
                let fps = cel.fps.unwrap_or(FPS_CELEBRACAO_PADRAO);
                if (FPS_MIN..=FPS_MAX).contains(&fps) {
                    if let Some(quadros) = cel.quadros {
                        if (1..=QUADROS_MAX).contains(&quadros) {
                            return Some(InfoDanca { arquivo, quadros, fps });
                        }
                    } else if folha_header_valida(&caminho) {
                        return Some(InfoDanca { arquivo, quadros: 0, fps });
                    }
                }
            }
        }
    }
    if let Some(danca) = info_danca(pasta) {
        return Some(danca);
    }
    let auto = pasta.join("celebration.webp");
    if auto.is_file() && folha_header_valida(&auto) {
        return Some(InfoDanca {
            arquivo: "celebration.webp".into(),
            quadros: 0,
            fps: FPS_CELEBRACAO_PADRAO,
        });
    }
    None
}

/// Fala/frase opcional declarada em `"celebration": { "line" | "fala": "..." }`.
pub fn fala_celebracao(pasta: &Path) -> Option<String> {
    let fala = ler_pet_json(pasta)?.celebration?.fala?;
    let limpo = fala.trim();
    (!limpo.is_empty()).then(|| limpo.to_string())
}

/// Quadros da dança, lidos da grade de 8 colunas (192×208 por célula) e reduzidos pela escala.
/// Quando `info.quadros == 0`, conta as células não vazias na própria folha ao carregar.
pub fn carregar_danca(pasta: &Path, info: &InfoDanca, escala: f32) -> Result<Vec<Quadro>, String> {
    carregar_grade(pasta, &info.arquivo, info.quadros, escala, "dança")
}

/// Como `carregar_danca`, mas preenche `info.quadros` quando estava adiado (`0`) para `duracao_s()` refletir o total real.
pub fn carregar_danca_resolvendo(pasta: &Path, info: &mut InfoDanca, escala: f32) -> Result<Vec<Quadro>, String> {
    let quadros = carregar_danca(pasta, info, escala)?;
    if info.quadros == 0 {
        info.quadros = quadros.len() as u32;
    }
    Ok(quadros)
}

/// As 16 poses da folha de golpes (mesma grade da dança).
pub fn carregar_golpes(pasta: &Path, arquivo: &str, escala: f32) -> Result<Vec<Quadro>, String> {
    carregar_grade(pasta, arquivo, crate::gesto::POSES_GOLPE as u32, escala, "golpes")
}

fn carregar_grade(pasta: &Path, arquivo: &str, quadros: u32, escala: f32, oque: &str) -> Result<Vec<Quadro>, String> {
    if quadros > QUADROS_MAX {
        return Err(format!("{}: {oque} excede {QUADROS_MAX} quadros ({quadros})", pasta.display()));
    }
    let caminho = atlas::arquivo_na_pasta(pasta, arquivo)
        .ok_or_else(|| format!("{}: arquivo de {oque} inválido: {arquivo}", pasta.display()))?;
    let img = atlas::abrir_imagem_segura(&caminho, LARGURA_FOLHA, MAX_ALTURA_FOLHA)
        .map_err(|e| format!("{}: folha de {oque} ilegível: {e}", pasta.display()))?;
    let pixel_art = atlas::eh_pixel_art(&img);
    if quadros == 0 {
        if img.width() != LARGURA_FOLHA || img.height() < CELULA_A {
            return Err(format!(
                "{}: folha de {oque} {}x{} inválida",
                pasta.display(),
                img.width(),
                img.height()
            ));
        }
        let linhas = img.height() / CELULA_A;
        let mut saida = Vec::new();
        'externo: for linha in 0..linhas {
            for col in 0..COLUNAS {
                if celula_nao_vazia(&img, col, linha) {
                    saida.push(celula_com_filtro(&img, col, linha, escala, pixel_art));
                    if saida.len() >= QUADROS_MAX as usize {
                        break 'externo;
                    }
                }
            }
        }
        if saida.is_empty() {
            return Err(format!("{}: folha de {oque} sem quadros visíveis", pasta.display()));
        }
        return Ok(saida);
    }
    let linhas = quadros.div_ceil(COLUNAS);
    if img.width() != LARGURA_FOLHA || img.height() < linhas * CELULA_A {
        return Err(format!("{}: folha de {oque} {}x{} não cabe {quadros} quadros", pasta.display(), img.width(), img.height()));
    }
    Ok((0..quadros).map(|i| celula_com_filtro(&img, i % COLUNAS, i / COLUNAS, escala, pixel_art)).collect())
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;
    use image::{Rgba, RgbaImage};

    const JSON_OK: &str = r#"{"spritesheetPath":"f.webp","engine":{"danca":{"arquivo":"danca.png","quadros":10,"fps":16}}}"#;

    /// Célula i (em ordem de leitura) com R = i.
    fn folha_danca(linhas: u32) -> RgbaImage {
        RgbaImage::from_fn(1536, linhas * 208, |x, y| Rgba([((y / 208) * 8 + x / 192) as u8, 0, 0, 255]))
    }

    fn pasta_com(nome: &str, json: &str) -> std::path::PathBuf {
        let p = pasta_temp(nome);
        std::fs::write(p.join("pet.json"), json).unwrap();
        p
    }

    #[test]
    fn le_a_danca_declarada_no_pet_json() {
        let info = info_danca(&pasta_com("danca-info", JSON_OK)).unwrap();
        assert_eq!(info, InfoDanca { arquivo: "danca.png".into(), quadros: 10, fps: 16.0 });
        assert_eq!(info.duracao_s(), 0.625);
    }

    #[test]
    fn pet_sem_danca_nao_tem_info() {
        assert!(info_danca(&pasta_com("danca-sem", r#"{"spritesheetPath":"f.webp"}"#)).is_none());
    }

    #[test]
    fn fps_fora_da_faixa_invalida_a_danca() {
        let json = JSON_OK.replace("\"fps\":16", "\"fps\":0");
        assert!(info_danca(&pasta_com("danca-fps", &json)).is_none());
    }

    #[test]
    fn carrega_os_quadros_na_ordem_da_grade() {
        let p = pasta_com("danca-ok", JSON_OK);
        folha_danca(2).save(p.join("danca.png")).unwrap();
        let quadros = carregar_danca(&p, &info_danca(&p).unwrap(), 0.5).unwrap();
        assert_eq!(quadros.len(), 10);
        assert_eq!((quadros[9].largura, quadros[9].altura), (96, 104));
        assert_eq!(quadros[9].bgra[2], 9, "10º quadro = 2ª linha, 2ª coluna");
    }

    #[test]
    fn recusa_folha_pequena_demais() {
        let p = pasta_com("danca-curta", JSON_OK);
        folha_danca(1).save(p.join("danca.png")).unwrap();
        assert!(carregar_danca(&p, &info_danca(&p).unwrap(), 1.0).is_err());
    }

    #[test]
    fn recusa_arquivo_fora_da_pasta() {
        let p = pasta_com("danca-travessia", &JSON_OK.replace("danca.png", "../x.png"));
        let erro = carregar_danca(&p, &info_danca(&p).unwrap(), 1.0).err().unwrap();
        assert!(erro.contains("inválido"), "{erro}");
    }

    #[test]
    fn le_bloco_celebration_com_aliases_e_fala() {
        let json = r#"{"celebration":{"spritesheetPath":"cel.webp","frames":12,"fps":15,"line":"BOOP!"}}"#;
        let p = pasta_com("cel-json", json);
        assert_eq!(
            info_celebracao(&p),
            Some(InfoDanca { arquivo: "cel.webp".into(), quadros: 12, fps: 15.0 })
        );
        assert_eq!(fala_celebracao(&p).as_deref(), Some("BOOP!"));

        let json_pt = r#"{"celebration":{"arquivo":"festa.webp","quadros":8,"fps":10,"fala":"  YAY!  "}}"#;
        let p2 = pasta_com("cel-json-pt", json_pt);
        assert_eq!(
            info_celebracao(&p2),
            Some(InfoDanca { arquivo: "festa.webp".into(), quadros: 8, fps: 10.0 })
        );
        assert_eq!(fala_celebracao(&p2).as_deref(), Some("YAY!"));
    }

    #[test]
    fn autodetecta_celebration_webp_sem_json_e_conta_apenas_ao_carregar() {
        let p = pasta_temp("cel-auto");
        let mut img = RgbaImage::from_pixel(1536, 416, Rgba([0, 0, 0, 0]));
        // 5 células não vazias na grade 8x2
        for i in 0..5u32 {
            let (col, lin) = (i % 8, i / 8);
            img.put_pixel(col * 192 + 5, lin * 208 + 5, Rgba([255, 0, 0, 255]));
        }
        img.save(p.join("celebration.webp")).unwrap();
        let mut info = info_celebracao(&p).unwrap();
        assert_eq!(info, InfoDanca { arquivo: "celebration.webp".into(), quadros: 0, fps: 12.0 });
        assert_eq!(fala_celebracao(&p), None);
        let quadros = carregar_danca_resolvendo(&p, &mut info, 1.0).unwrap();
        assert_eq!(quadros.len(), 5);
        assert_eq!(info.quadros, 5);
    }

    #[test]
    fn ler_pet_json_aceita_bom_e_alias_spritesheetpath() {
        let p = pasta_com("cel-bom", "\u{feff}{\"celebration\":{\"spriteSheetPath\":\"festa.webp\",\"frames\":4}}");
        let info = info_celebracao(&p).unwrap();
        assert_eq!(info, InfoDanca { arquivo: "festa.webp".into(), quadros: 4, fps: 12.0 });
    }
}
