//! Installed overlay entities with display name, accent-insensitive search, and cached gallery thumbnails.
use crate::atlas;
#[cfg(test)]
use crate::atlas::{CELULA_A, CELULA_L};
use crate::config;
use image::codecs::webp::WebPEncoder;
#[cfg(test)]
use image::imageops::FilterType;
use image::{imageops, ExtendedColorType, ImageEncoder, RgbaImage};
use serde::Deserialize;
use std::io::{BufWriter, Write};
use std::path::Path;

#[cfg(test)]
pub const MINI_L: u32 = CELULA_L / 2;
#[cfg(test)]
pub const MINI_A: u32 = CELULA_A / 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Categoria {
    Todos,
    Geometric,
    Robots,
    Minimal,
    Abstract,
    Custom,
}

impl Categoria {
    pub const TODOS: [Categoria; 6] = [
        Categoria::Todos,
        Categoria::Geometric,
        Categoria::Robots,
        Categoria::Minimal,
        Categoria::Abstract,
        Categoria::Custom,
    ];

    pub fn rotulo(self) -> &'static str {
        match self {
            Categoria::Todos => "All",
            Categoria::Geometric => "Geometric",
            Categoria::Robots => "Robots",
            Categoria::Minimal => "Minimal",
            Categoria::Abstract => "Abstract",
            Categoria::Custom => "Custom",
        }
    }

    pub fn de_str(s: &str) -> Option<Categoria> {
        match normalizar(s).trim() {
            "todos" | "all" => Some(Categoria::Todos),
            "geometric" | "geometry" | "geo" | "shapes" | "orb" => Some(Categoria::Geometric),
            "robots" | "robot" | "bot" | "bots" | "mech" | "drone" => Some(Categoria::Robots),
            "minimal" | "minimalist" | "pixel" | "lite" => Some(Categoria::Minimal),
            "abstract" | "procedural" | "synth" | "fx" => Some(Categoria::Abstract),
            "custom" | "community" | "other" | "misc" | "comunidade" => Some(Categoria::Custom),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub nome: String,
    pub danca: bool,
    pub categoria: Categoria,
    pub folha_rel: Option<String>,
    busca: String,
}

#[derive(Deserialize)]
struct PetJson {
    #[serde(rename = "displayName")]
    nome: Option<String>,
    #[serde(rename = "spritesheetPath", alias = "spriteSheetPath")]
    folha: Option<String>,
    category: Option<String>,
    pack: Option<String>,
    celebration: Option<serde_json::Value>,
    engine: Option<serde_json::Value>,
}

fn ler_pet(pasta: &Path) -> Option<PetJson> {
    let texto = std::fs::read_to_string(pasta.join("pet.json")).ok()?;
    serde_json::from_str(texto.trim_start_matches('\u{feff}')).ok()
}

fn contem_palavra(texto: &str, palavra: &str) -> bool {
    let bytes = texto.as_bytes();
    let mut inicio = 0;
    while let Some(rel) = texto[inicio..].find(palavra) {
        let pos = inicio + rel;
        let fim = pos + palavra.len();
        let antes_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let depois_ok = fim == bytes.len() || !bytes[fim].is_ascii_alphanumeric();
        if antes_ok && depois_ok {
            return true;
        }
        inicio = pos + 1;
    }
    false
}

fn inferir_categoria(id: &str, nome: &str) -> Categoria {
    let texto = normalizar(&format!("{id} {nome}"));
    const ROBOTS: &[&str] = &["bot", "robot", "droid", "mech", "drone", "servo", "automaton"];
    if ROBOTS.iter().any(|k| contem_palavra(&texto, k)) {
        return Categoria::Robots;
    }
    const GEOMETRIC: &[&str] = &["orb", "cube", "sphere", "prism", "hex", "poly", "geo", "torus", "diamond"];
    if GEOMETRIC.iter().any(|k| contem_palavra(&texto, k)) {
        return Categoria::Geometric;
    }
    const MINIMAL: &[&str] = &["min", "minimal", "dot", "glyph", "pixel", "lite", "mono", "line"];
    if MINIMAL.iter().any(|k| contem_palavra(&texto, k)) {
        return Categoria::Minimal;
    }
    const ABSTRACT: &[&str] = &["wave", "pulse", "spark", "aura", "orbit", "node", "vector", "flux"];
    if ABSTRACT.iter().any(|k| contem_palavra(&texto, k)) {
        return Categoria::Abstract;
    }
    Categoria::Custom
}

/// Display name (`displayName`), falling back to the folder id when missing.
pub fn nome(pastas: &Path, id: &str) -> String {
    ler_pet(&pastas.join(id)).and_then(|p| p.nome).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| id.to_string())
}

/// All installed entities, sorted alphabetically by normalized display name.
pub fn listar(pastas: &Path) -> Vec<Item> {
    let mut itens: Vec<Item> = config::listar_pets(pastas)
        .into_iter()
        .map(|id| {
            let pet = ler_pet(&pastas.join(&id));
            let danca = pet.as_ref().is_some_and(|p| {
                p.celebration.is_some() || p.engine.as_ref().is_some_and(|m| m.get("danca").is_some())
            });
            let cat_explicita = pet.as_ref().and_then(|p| {
                p.category
                    .as_deref()
                    .and_then(Categoria::de_str)
                    .or_else(|| p.pack.as_deref().and_then(Categoria::de_str))
            });
            let (nome_opt, folha_rel) = match pet {
                Some(p) => (p.nome, p.folha),
                None => (None, None),
            };
            let nome = nome_opt
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            let categoria = cat_explicita.unwrap_or_else(|| inferir_categoria(&id, &nome));
            let busca = normalizar(&format!("{nome} {id}"));
            Item { id, nome, danca, categoria, folha_rel, busca }
        })
        .collect();
    itens.sort_by_key(|i| normalizar(&i.nome));
    itens
}

/// Lowercase and strip diacritics so accent-free queries match accented display names.
pub fn normalizar(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            _ => c,
        })
        .collect()
}

/// Indices of items in `cat` matching every whitespace-separated query token.
pub fn filtrar_categoria(itens: &[Item], cat: Categoria, texto: &str) -> Vec<usize> {
    let palavras: Vec<String> = normalizar(texto).split_whitespace().map(String::from).collect();
    (0..itens.len())
        .filter(|&i| {
            (cat == Categoria::Todos || itens[i].categoria == cat)
                && palavras.iter().all(|p| itens[i].busca.contains(p.as_str()))
        })
        .collect()
}

/// Indices of items matching every whitespace-separated token across all categories.
#[cfg(test)]
pub fn filtrar(itens: &[Item], texto: &str) -> Vec<usize> {
    filtrar_categoria(itens, Categoria::Todos, texto)
}

#[cfg(test)]
fn ajustar_miniatura(img: RgbaImage) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    if w == MINI_L && h == MINI_A {
        return Some(img);
    }
    let encaixada = if w > MINI_L || h > MINI_A {
        let escala = (MINI_L as f32 / w as f32).min(MINI_A as f32 / h as f32);
        let nw = ((w as f32 * escala).round() as u32).clamp(1, MINI_L);
        let nh = ((h as f32 * escala).round() as u32).clamp(1, MINI_A);
        imageops::resize(&img, nw, nh, FilterType::Nearest)
    } else {
        img
    };
    let mut tela = RgbaImage::new(MINI_L, MINI_A);
    let dx = (MINI_L - encaixada.width()) / 2;
    let dy = (MINI_A - encaixada.height()) / 2;
    imageops::replace(&mut tela, &encaixada, dx as i64, dy as i64);
    Some(tela)
}

fn ajustar_miniatura_nitida(img: RgbaImage, largura: u32, altura: u32) -> Option<RgbaImage> {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    if w == largura && h == altura {
        return Some(img);
    }
    let pixel_art = atlas::eh_pixel_art(&img);
    let encaixada = if w != largura || h != altura {
        let escala = (largura as f32 / w as f32).min(altura as f32 / h as f32);
        let nw = ((w as f32 * escala).round() as u32).clamp(1, largura);
        let nh = ((h as f32 * escala).round() as u32).clamp(1, altura);
        atlas::redimensionar_nitido(&img, nw, nh, pixel_art)
    } else {
        img
    };
    let mut tela = RgbaImage::new(largura, altura);
    let dx = (largura - encaixada.width()) / 2;
    let dy = (altura - encaixada.height()) / 2;
    imageops::replace(&mut tela, &encaixada, dx as i64, dy as i64);
    Some(tela)
}

fn gravar_cache_miniatura(cache: &Path, id: &str, largura: u32, altura: u32, mini: &RgbaImage) {
    if let Err(e) = std::fs::create_dir_all(cache) {
        crate::log::registrar(&format!("thumbnail cache failed to create directory: {e}"));
        return;
    }
    let destino = cache.join(format!("{id}_hd_{largura}x{altura}.webp"));
    let tmp = cache.join(format!("{id}_hd_{largura}x{altura}.tmp.webp"));
    let ok = (|| -> Result<(), String> {
        let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut w = BufWriter::new(f);
        WebPEncoder::new_lossless(&mut w)
            .write_image(mini.as_raw(), mini.width(), mini.height(), ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        Ok(())
    })()
    .and_then(|()| std::fs::rename(&tmp, &destino).map_err(|e| e.to_string()));
    if ok.is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    let png = cache.join(format!("{id}_hd_{largura}x{altura}.png"));
    if let Err(e) = mini.save(&png) {
        crate::log::registrar(&format!("HD thumbnail for {id} failed to cache: {e}"));
    }
}

/// Physical-resolution thumbnail (`largura x altura`), reusing `folha_rel` from `Item`.
pub fn miniatura_nitida_com_folha(
    pastas: &Path,
    cache: &Path,
    id: &str,
    folha_rel: Option<&str>,
    largura: u32,
    altura: u32,
) -> Option<RgbaImage> {
    let (largura, altura) = (largura.max(1), altura.max(1));
    let pasta = pastas.join(id);
    let data = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let folha = folha_rel.and_then(|f| atlas::arquivo_na_pasta(&pasta, f));

    if let Some(ref folha_path) = folha {
        if let Some(data_folha) = data(folha_path) {
            for cand in [
                cache.join(format!("{id}_hd_{largura}x{altura}.webp")),
                cache.join(format!("{id}_hd_{largura}x{altura}.png")),
            ] {
                if let Some(data_cache) = data(&cand) {
                    if data_cache >= data_folha {
                        if let Ok(img) = atlas::abrir_imagem_segura(&cand, largura, altura) {
                            if img.dimensions() == (largura, altura) {
                                return Some(img);
                            }
                        }
                    }
                }
            }
            if let Ok(img) =
                atlas::abrir_imagem_segura(folha_path, atlas::MAX_LADO_IMAGEM_SEGURO, atlas::MAX_LADO_IMAGEM_SEGURO)
            {
                let mini = atlas::primeiro_quadro_nitido(&img, largura, altura);
                if mini.dimensions() == (largura, altura) {
                    gravar_cache_miniatura(cache, id, largura, altura, &mini);
                    return Some(mini);
                }
            }
        }
    }

    let thumb = pasta.join("thumb.webp");
    if thumb.is_file() {
        if let Ok(img) = atlas::abrir_imagem_segura(&thumb, 512, 512) {
            return ajustar_miniatura_nitida(img, largura, altura);
        }
    }
    None
}

/// Physical-resolution thumbnail extracted directly from the sprite sheet with lossless WebP caching.
pub fn miniatura_nitida(pastas: &Path, cache: &Path, id: &str, largura: u32, altura: u32) -> Option<RgbaImage> {
    let pasta = pastas.join(id);
    let folha = ler_pet(&pasta).and_then(|p| p.folha);
    miniatura_nitida_com_folha(pastas, cache, id, folha.as_deref(), largura, altura)
}

#[cfg(test)]
/// First idle frame at half scale, reading `thumb.webp` directly when present, otherwise cached PNG or sheet.
pub fn miniatura(pastas: &Path, cache: &Path, id: &str) -> Option<RgbaImage> {
    let pasta = pastas.join(id);
    let thumb = pasta.join("thumb.webp");
    if thumb.is_file() {
        if let Ok(img) = atlas::abrir_imagem_segura(&thumb, 512, 512) {
            if let Some(mini) = ajustar_miniatura(img) {
                return Some(mini);
            }
        }
    }
    let folha = atlas::arquivo_na_pasta(&pasta, &ler_pet(&pasta)?.folha?)?;
    let guardada = cache.join(format!("{id}.png"));
    let data = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if data(&guardada).is_some() && data(&guardada) >= data(&folha) {
        if let Ok(img) = atlas::abrir_imagem_segura(&guardada, MINI_L, MINI_A) {
            return Some(img);
        }
    }
    let img = atlas::abrir_imagem_segura(&folha, atlas::MAX_LADO_IMAGEM_SEGURO, atlas::MAX_LADO_IMAGEM_SEGURO).ok()?;
    if img.width() < CELULA_L || img.height() < CELULA_A {
        return None;
    }
    let celula = imageops::crop_imm(&img, 0, 0, CELULA_L, CELULA_A).to_image();
    let mini = imageops::resize(&celula, MINI_L, MINI_A, FilterType::Nearest);
    let salvou = std::fs::create_dir_all(cache).map_err(|e| e.to_string()).and_then(|_| mini.save(&guardada).map_err(|e| e.to_string()));
    if let Err(e) = salvou {
        crate::log::registrar(&format!("thumbnail for {id} failed to cache: {e}"));
    }
    Some(mini)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;

    fn pet(pastas: &Path, id: &str, json: &str) {
        std::fs::create_dir_all(pastas.join(id)).unwrap();
        std::fs::write(pastas.join(id).join("pet.json"), json).unwrap();
    }

    fn catalogo(nome: &str) -> std::path::PathBuf {
        let p = pasta_temp(nome);
        pet(&p, "demo-orb", r#"{"displayName":"Órbita 01 (Geometric)","spritesheetPath":"f.webp","engine":{"danca":{}}}"#);
        pet(&p, "demo-bot", r#"{"displayName":"Demo Bot","spritesheetPath":"f.webp"}"#);
        pet(&p, "sem-nome", r#"{"spritesheetPath":"f.webp"}"#);
        p
    }

    #[test]
    fn lista_pelo_nome_de_exibicao_em_ordem_alfabetica() {
        let itens = listar(&catalogo("cat-lista"));
        let nomes: Vec<&str> = itens.iter().map(|i| i.nome.as_str()).collect();
        assert_eq!(nomes, ["Demo Bot", "Órbita 01 (Geometric)", "sem-nome"]);
        assert!(itens[1].danca && !itens[0].danca);
    }

    #[test]
    fn busca_ignora_acento_e_maiuscula() {
        let itens = listar(&catalogo("cat-busca"));
        assert_eq!(filtrar(&itens, "ORBITA"), [1]);
        assert_eq!(filtrar(&itens, "geometric 01"), [1]);
        assert_eq!(filtrar(&itens, "demo-orb"), [1], "also matches folder id");
    }

    #[test]
    fn busca_vazia_mostra_todos_e_sem_resultado_mostra_nada() {
        let itens = listar(&catalogo("cat-vazia"));
        assert_eq!(filtrar(&itens, "  "), [0, 1, 2]);
        assert!(filtrar(&itens, "nonexistent").is_empty());
    }

    #[test]
    fn miniatura_recorta_o_primeiro_quadro_e_guarda_no_cache() {
        let p = catalogo("cat-mini");
        RgbaImage::from_pixel(1536, 1872, image::Rgba([10, 20, 30, 255])).save(p.join("demo-bot").join("f.png")).unwrap();
        std::fs::write(p.join("demo-bot").join("pet.json"), r#"{"spritesheetPath":"f.png"}"#).unwrap();
        let cache = p.join("cache");
        let mini = miniatura(&p, &cache, "demo-bot").unwrap();
        assert_eq!(mini.dimensions(), (96, 104));
        assert!(cache.join("demo-bot.png").is_file());
        assert_eq!(miniatura(&p, &cache, "demo-bot").unwrap(), mini);
    }

    #[test]
    fn miniatura_de_pet_sem_folha_e_none() {
        let p = catalogo("cat-sem-folha");
        assert!(miniatura(&p, &p.join("cache"), "demo-bot").is_none());
    }

    #[test]
    fn miniatura_usa_thumb_webp_sem_abrir_spritesheet() {
        let p = pasta_temp("cat-thumb");
        pet(&p, "solo-thumb", r#"{"displayName":"Thumb","spritesheetPath":"nao-existe.webp"}"#);
        let thumb = RgbaImage::from_pixel(64, 64, image::Rgba([25, 180, 90, 255]));
        thumb.save(p.join("solo-thumb").join("thumb.webp")).unwrap();

        let cache = p.join("cache");
        let mini = miniatura(&p, &cache, "solo-thumb").unwrap();
        assert_eq!(mini.dimensions(), (MINI_L, MINI_A));
        assert_eq!(mini.get_pixel(0, 0).0[3], 0);
        assert_eq!(mini.get_pixel(16, 20).0, [25, 180, 90, 255]);
        assert!(!cache.join("solo-thumb.png").exists());
    }

    #[test]
    fn categoria_lida_do_json_ou_inferida_e_filtrada() {
        let p = pasta_temp("cat-categorias");
        pet(&p, "demo-bot", r#"{"displayName":"Demo Bot","spritesheetPath":"f.webp"}"#);
        pet(&p, "geo-cube", r#"{"displayName":"Geo Cube","spritesheetPath":"f.webp"}"#);
        pet(&p, "pixel-dot", r#"{"displayName":"Pixel Dot","spritesheetPath":"f.webp"}"#);
        pet(&p, "wave-pulse", r#"{"displayName":"Wave Pulse","spritesheetPath":"f.webp"}"#);
        pet(&p, "custom-pack", r#"{"displayName":"Custom Entity","pack":"Abstract","spritesheetPath":"f.webp"}"#);
        pet(&p, "plain-item", r#"{"displayName":"Plain Item","spritesheetPath":"f.webp"}"#);
        let itens = listar(&p);
        let cat_de = |id: &str| itens.iter().find(|i| i.id == id).unwrap().categoria;
        assert_eq!(cat_de("demo-bot"), Categoria::Robots);
        assert_eq!(cat_de("geo-cube"), Categoria::Geometric);
        assert_eq!(cat_de("pixel-dot"), Categoria::Minimal);
        assert_eq!(cat_de("wave-pulse"), Categoria::Abstract);
        assert_eq!(cat_de("custom-pack"), Categoria::Abstract);
        assert_eq!(cat_de("plain-item"), Categoria::Custom);

        assert_eq!(Categoria::de_str("Robots"), Some(Categoria::Robots));
        assert_eq!(Categoria::de_str("Abstract"), Some(Categoria::Abstract));
        assert_eq!(Categoria::de_str("unknown-cat"), None);

        let only_abstract = filtrar_categoria(&itens, Categoria::Abstract, "");
        assert_eq!(only_abstract.len(), 2);
        let only_pulse = filtrar_categoria(&itens, Categoria::Abstract, "pulse");
        assert_eq!(only_pulse.len(), 1);
        assert_eq!(itens[only_pulse[0]].id, "wave-pulse");
    }

    #[test]
    fn categoria_aliases_parse_neutrally() {
        assert_eq!(Categoria::TODOS.len(), 6);
        assert_eq!(Categoria::Geometric.rotulo(), "Geometric");
        for alias in ["geometric", "geometry", "geo", "shapes", "orb"] {
            assert_eq!(Categoria::de_str(alias), Some(Categoria::Geometric), "alias={alias}");
        }
        for alias in ["robots", "robot", "bot", "bots", "mech", "drone"] {
            assert_eq!(Categoria::de_str(alias), Some(Categoria::Robots), "alias={alias}");
        }
        for alias in ["minimal", "minimalist", "pixel", "lite"] {
            assert_eq!(Categoria::de_str(alias), Some(Categoria::Minimal), "alias={alias}");
        }
        for alias in ["abstract", "procedural", "synth", "fx"] {
            assert_eq!(Categoria::de_str(alias), Some(Categoria::Abstract), "alias={alias}");
        }
        for alias in ["custom", "community", "other", "misc"] {
            assert_eq!(Categoria::de_str(alias), Some(Categoria::Custom), "alias={alias}");
        }
    }

    #[test]
    fn categoria_infere_familias_genericas() {
        assert_eq!(inferir_categoria("servo-drone", "Servo Drone"), Categoria::Robots);
        assert_eq!(inferir_categoria("mech-unit", "Mech Unit"), Categoria::Robots);
        assert_eq!(inferir_categoria("hex-prism", "Hex Prism"), Categoria::Geometric);
        assert_eq!(inferir_categoria("torus-01", "Torus 01"), Categoria::Geometric);
        assert_eq!(inferir_categoria("mono-glyph", "Mono Glyph"), Categoria::Minimal);
        assert_eq!(inferir_categoria("spark-node", "Spark Node"), Categoria::Abstract);
        assert_eq!(inferir_categoria("untagged", "Untagged"), Categoria::Custom);
    }

    #[test]
    fn miniatura_nitida_gera_cache_webp_no_tamanho_fisico_do_dpi() {
        let p = pasta_temp("cat-mini-hd");
        let pet_dir = p.join("orb");
        std::fs::create_dir_all(&pet_dir).unwrap();
        let mut folha = RgbaImage::from_pixel(1536, 1872, image::Rgba([0, 0, 0, 0]));
        for y in 20..195u32 {
            for x in 40..150u32 {
                folha.put_pixel(x, y, image::Rgba([(x * 2 % 255) as u8, (y * 2 % 255) as u8, 210, 255]));
            }
        }
        let folha_path = pet_dir.join("sheet.webp");
        folha.save(&folha_path).unwrap();
        std::fs::write(pet_dir.join("pet.json"), r#"{"id":"orb","displayName":"Demo Orb","spritesheetPath":"sheet.webp"}"#).unwrap();

        let cache = p.join("cache");
        let mini = miniatura_nitida(&p, &cache, "orb", 120, 130).unwrap();
        assert_eq!(mini.dimensions(), (120, 130));
        let arq_cache = cache.join("orb_hd_120x130.webp");
        assert!(arq_cache.is_file(), "HD WebP cache file must exist");

        let min_y = (0..130u32).find(|&y| (0..120u32).any(|x| mini.get_pixel(x, y).0[3] >= 16)).unwrap();
        let max_y = (0..130u32).rev().find(|&y| (0..120u32).any(|x| mini.get_pixel(x, y).0[3] >= 16)).unwrap();
        assert!(max_y - min_y > 90, "thumbnail must not shrink to 64px: height={}", max_y - min_y);

        std::fs::write(&folha_path, b"invalid").unwrap();
        let antigo = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&folha_path).unwrap().set_modified(antigo).unwrap();
        let mini_cache = miniatura_nitida(&p, &cache, "orb", 120, 130).unwrap();
        assert_eq!(mini_cache.dimensions(), (120, 130));
    }

    #[test]
    fn listar_preenche_folha_rel_e_aceita_alias_spritesheetpath() {
        let p = pasta_temp("cat-folha-rel");
        pet(&p, "a", r#"{"displayName":"Alpha","spriteSheetPath":"folha-a.webp"}"#);
        let itens = listar(&p);
        assert_eq!(itens.len(), 1);
        assert_eq!(itens[0].folha_rel.as_deref(), Some("folha-a.webp"));
        RgbaImage::from_pixel(64, 64, image::Rgba([20, 140, 220, 255]))
            .save(p.join("a").join("folha-a.webp"))
            .unwrap();
        let mini = miniatura_nitida_com_folha(&p, &p.join("cache"), "a", itens[0].folha_rel.as_deref(), 96, 104).unwrap();
        assert_eq!(mini.dimensions(), (96, 104));
    }
}
