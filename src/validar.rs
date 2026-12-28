//! Package validator (directory or `.zip`) for v1/v2 sprite atlas format + engine extensions.
use crate::atlas::{self, CELULA_A, CELULA_L};
use crate::importar;
use crc32fast::Hasher;
use image::RgbaImage;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const COLUNAS: u32 = 8;
const LARGURA_FOLHA: u32 = 1536;
const ALTURA_V1: u32 = 1872;
const ALTURA_V2: u32 = 2288;
const ALTURA_V2_CELEBRAR: u32 = 2496;
const COLUNAS_USADAS: [u32; 9] = [6, 8, 8, 4, 5, 8, 6, 6, 6];
const ALPHA_OPACO: u8 = 16;
const MIN_PIXELS_CELULA: usize = 16;
const ERRO_DERIVA_PE_PX: u32 = 12;
const AVISO_DERIVA_PE_PX: u32 = 6;
const AVISO_FOLHA_BYTES: u64 = 5 * 1024 * 1024 / 2;
const ERRO_FOLHA_BYTES: u64 = 8 * 1024 * 1024;
const THUMB_MAX_BYTES: u64 = 64 * 1024;
const THUMB_MAX_LADO: u32 = 128;
const MAX_ALTURA_SECUNDARIA: u32 = 32 * CELULA_A;

static SEQ_VAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Serialize)]
pub struct RelatorioValidacao {
    pub valido: bool,
    pub versao: Option<u8>,
    pub disco_bytes: u64,
    pub ram_exibicao_kb: u32,
    pub erros: Vec<String>,
    pub avisos: Vec<String>,
    pub info: String,
}

fn tamanho_pasta_bytes(pasta: &Path) -> u64 {
    let Ok(entradas) = std::fs::read_dir(pasta) else { return 0 };
    entradas
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn estimar_ram_exibicao_kb(versao: u8, quadros_lin11: usize) -> u32 {
    let quadros_v1: usize = COLUNAS_USADAS
        .iter()
        .enumerate()
        .filter(|&(lin, _)| lin != crate::atlas::Anim::Falhar as usize)
        .map(|(_, &n)| n as usize)
        .sum();
    let quadros_olhar = if versao >= 2 { 16 } else { 0 };
    let total_quadros = quadros_v1 + quadros_olhar + quadros_lin11;
    let bytes_por_quadro = (CELULA_L / 2) as u64 * (CELULA_A / 2) as u64 * 4;
    (total_quadros as u64 * bytes_por_quadro).div_ceil(1024) as u32
}

fn validar_thumb(pasta: &Path, erros: &mut Vec<String>) {
    let thumb_path = pasta.join("thumb.webp");
    if !thumb_path.exists() {
        return;
    }
    if !thumb_path.is_file() {
        erros.push("thumb.webp não é um arquivo válido".into());
        return;
    }
    let thumb_bytes = std::fs::metadata(&thumb_path).map(|m| m.len()).unwrap_or(0);
    if thumb_bytes > THUMB_MAX_BYTES {
        erros.push(format!("thumb.webp excede 64 KiB ({thumb_bytes} bytes)"));
    }
    match atlas::ler_dimensoes_imagem(&thumb_path, atlas::MAX_LADO_IMAGEM_SEGURO, atlas::MAX_LADO_IMAGEM_SEGURO) {
        Ok((tw, th)) => {
            if tw == 0 || th == 0 || tw > THUMB_MAX_LADO || th > THUMB_MAX_LADO {
                erros.push(format!(
                    "thumb.webp com dimensões {tw}x{th} inválidas (máximo {THUMB_MAX_LADO}x{THUMB_MAX_LADO})"
                ));
            } else if let Err(e) = atlas::abrir_imagem_segura(&thumb_path, THUMB_MAX_LADO, THUMB_MAX_LADO) {
                erros.push(format!("thumb.webp ilegível: {e}"));
            }
        }
        Err(e) => erros.push(format!("thumb.webp ilegível: {e}")),
    }
}

fn contar_opacos_celula(img: &RgbaImage, col: u32, linha: u32) -> usize {
    let (x0, y0) = (col * CELULA_L, linha * CELULA_A);
    let mut n = 0usize;
    for y in y0..y0 + CELULA_A {
        for x in x0..x0 + CELULA_L {
            if img.get_pixel(x, y).0[3] >= ALPHA_OPACO {
                n += 1;
            }
        }
    }
    n
}

fn hash_celula(img: &RgbaImage, col: u32, linha: u32) -> u32 {
    let (x0, y0) = (col * CELULA_L, linha * CELULA_A);
    let mut h = Hasher::new();
    for y in y0..y0 + CELULA_A {
        for x in x0..x0 + CELULA_L {
            h.update(&img.get_pixel(x, y).0);
        }
    }
    h.finalize()
}

fn validar_folha_secundaria(
    pasta: &Path,
    rotulo: &str,
    arquivo: &str,
    quadros_declarados: Option<u32>,
    erros: &mut Vec<String>,
) {
    let Some(caminho) = atlas::arquivo_na_pasta(pasta, arquivo) else {
        erros.push(format!("{rotulo}: caminho inválido '{arquivo}'"));
        return;
    };
    if !caminho.is_file() {
        erros.push(format!("{rotulo}: arquivo não encontrado '{arquivo}'"));
        return;
    }
    let (w, h) = match atlas::ler_dimensoes_imagem(
        &caminho,
        atlas::MAX_LADO_IMAGEM_SEGURO,
        atlas::MAX_LADO_IMAGEM_SEGURO,
    ) {
        Ok(dims) => dims,
        Err(e) => {
            erros.push(format!("{rotulo}: imagem ilegível '{arquivo}': {e}"));
            return;
        }
    };
    if w != LARGURA_FOLHA {
        erros.push(format!("{rotulo}: largura {w}px inválida (esperado {LARGURA_FOLHA}px)"));
        return;
    }
    if h > MAX_ALTURA_SECUNDARIA {
        erros.push(format!("{rotulo}: altura {h}px excede máximo permitido ({MAX_ALTURA_SECUNDARIA}px)"));
        return;
    }
    match quadros_declarados {
        Some(q) if q > 0 => {
            let min_h = q.div_ceil(COLUNAS) * CELULA_A;
            if h < min_h {
                erros.push(format!("{rotulo}: altura {h}px insuficiente para {q} quadros (mínimo {min_h}px)"));
                return;
            }
        }
        _ => {
            if h < CELULA_A || h % CELULA_A != 0 {
                erros.push(format!("{rotulo}: altura {h}px inválida (esperado múltiplo de {CELULA_A}px)"));
                return;
            }
        }
    }
    if let Err(e) = atlas::abrir_imagem_segura(&caminho, LARGURA_FOLHA, MAX_ALTURA_SECUNDARIA) {
        erros.push(format!("{rotulo}: imagem ilegível '{arquivo}': {e}"));
    }
}

fn formatar_lista_curta(itens: &[String]) -> String {
    if itens.len() <= 8 {
        itens.join(", ")
    } else {
        format!("{}, ... (+{})", itens[..8].join(", "), itens.len() - 8)
    }
}

fn eh_png_depuracao(nome: &str) -> bool {
    let low = nome.to_ascii_lowercase();
    low.ends_with(".png") && (low.starts_with("trabalhar_line_preview") || low.contains("_preview"))
}

/// Valida uma pasta de pet no disco e devolve relatório estruturado.
pub fn validar_pasta(pasta: &Path) -> RelatorioValidacao {
    let mut erros = Vec::new();
    let mut avisos = Vec::new();
    let rotulo_pasta = pasta.file_name().and_then(|s| s.to_str()).unwrap_or("pet").to_string();

    if !pasta.is_dir() {
        return RelatorioValidacao {
            valido: false,
            versao: None,
            disco_bytes: 0,
            ram_exibicao_kb: 0,
            erros: vec![format!("pasta não encontrada: {}", pasta.display())],
            avisos,
            info: rotulo_pasta,
        };
    }

    let disco_bytes = tamanho_pasta_bytes(pasta);
    let manifest_path = pasta.join("pet.json");
    let texto = match std::fs::read_to_string(&manifest_path) {
        Ok(t) => t,
        Err(e) => {
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes,
                ram_exibicao_kb: 0,
                erros: vec![format!("pet.json ausente ou ilegível: {e}")],
                avisos,
                info: rotulo_pasta,
            };
        }
    };
    let m: Value = match serde_json::from_str::<Value>(texto.trim_start_matches('\u{feff}')) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes,
                ram_exibicao_kb: 0,
                erros: vec!["pet.json precisa ser um objeto JSON".into()],
                avisos,
                info: rotulo_pasta,
            };
        }
        Err(e) => {
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes,
                ram_exibicao_kb: 0,
                erros: vec![format!("pet.json inválido: {e}")],
                avisos,
                info: rotulo_pasta,
            };
        }
    };

    let id = m.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    if id.is_none() {
        avisos.push("pet.json sem 'id' (será usado o nome da pasta)".into());
    }
    if m.get("displayName").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).is_none() {
        avisos.push("pet.json sem 'displayName'".into());
    }
    let nome_info = id.unwrap_or(&rotulo_pasta).to_string();

    let sheet_rel = m
        .get("spritesheetPath")
        .or_else(|| m.get("spriteSheetPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(sheet_rel) = sheet_rel else {
        erros.push("pet.json sem 'spritesheetPath'".into());
        return RelatorioValidacao {
            valido: false,
            versao: None,
            disco_bytes,
            ram_exibicao_kb: 0,
            erros,
            avisos,
            info: nome_info,
        };
    };
    let Some(sheet_path) = atlas::arquivo_na_pasta(pasta, sheet_rel) else {
        erros.push(format!("spritesheetPath inválido (travessia ou subpasta): '{sheet_rel}'"));
        return RelatorioValidacao {
            valido: false,
            versao: None,
            disco_bytes,
            ram_exibicao_kb: 0,
            erros,
            avisos,
            info: nome_info,
        };
    };
    if !sheet_path.is_file() {
        erros.push(format!("spritesheet não encontrado: '{sheet_rel}'"));
        return RelatorioValidacao {
            valido: false,
            versao: None,
            disco_bytes,
            ram_exibicao_kb: 0,
            erros,
            avisos,
            info: nome_info,
        };
    }

    let ext = sheet_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("webp") {
        avisos.push(format!("spritesheetPath usa '.{ext}' em vez de '.webp' (maior uso de disco)"));
    }
    let sheet_bytes = std::fs::metadata(&sheet_path).map(|m| m.len()).unwrap_or(0);
    if sheet_bytes > ERRO_FOLHA_BYTES {
        erros.push(format!(
            "spritesheet excede 8 MiB ({:.2} MiB)",
            sheet_bytes as f64 / (1024.0 * 1024.0)
        ));
    } else if sheet_bytes > AVISO_FOLHA_BYTES {
        avisos.push(format!(
            "spritesheet grande ({:.2} MiB > 2.5 MiB ideal)",
            sheet_bytes as f64 / (1024.0 * 1024.0)
        ));
    }

    let (w, h) = match atlas::ler_dimensoes_imagem(
        &sheet_path,
        atlas::MAX_LADO_IMAGEM_SEGURO,
        atlas::MAX_LADO_IMAGEM_SEGURO,
    ) {
        Ok(dims) => dims,
        Err(e) => {
            erros.push(format!("spritesheet ilegível '{sheet_rel}': {e}"));
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes,
                ram_exibicao_kb: 0,
                erros,
                avisos,
                info: nome_info,
            };
        }
    };
    let versao = match (w, h) {
        (LARGURA_FOLHA, ALTURA_V1) => Some(1),
        (LARGURA_FOLHA, ALTURA_V2 | ALTURA_V2_CELEBRAR) => Some(2),
        _ => None,
    };
    let Some(v) = versao else {
        erros.push(format!(
            "dimensões {w}x{h} inválidas (esperado 1536x1872 v1, 1536x2288 v2 ou 1536x2496 v2+linha 11)"
        ));
        return RelatorioValidacao {
            valido: false,
            versao: None,
            disco_bytes,
            ram_exibicao_kb: 0,
            erros,
            avisos,
            info: format!("{nome_info}: {w}x{h}"),
        };
    };
    let img = match atlas::abrir_imagem_segura(&sheet_path, LARGURA_FOLHA, ALTURA_V2_CELEBRAR) {
        Ok(i) => i,
        Err(e) => {
            erros.push(format!("spritesheet ilegível '{sheet_rel}': {e}"));
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes,
                ram_exibicao_kb: 0,
                erros,
                avisos,
                info: nome_info,
            };
        }
    };

    if let Some(val) = m.get("spriteVersionNumber") {
        match val.as_u64() {
            Some(decl) if decl == v as u64 => {}
            Some(decl) => erros.push(format!("spriteVersionNumber={decl} não bate com spritesheet v{v} ({w}x{h})")),
            None => erros.push("spriteVersionNumber deve ser um número inteiro (1 ou 2)".into()),
        }
    } else if v == 2 {
        avisos.push("spritesheet v2 sem 'spriteVersionNumber': 2 no pet.json".into());
    }

    // Transparência real (> 5% de pixels com alpha == 0).
    let total_px = (w as usize) * (h as usize);
    let transparentes = img.pixels().filter(|p| p.0[3] == 0).count();
    if transparentes * 100 <= total_px * 5 {
        erros.push("spritesheet sem transparência real (fundo opaco; menos de 5% dos pixels têm alpha == 0)".into());
    }

    // Células usadas nas linhas 0..8 não podem estar vazias.
    let mut vazias = Vec::new();
    for (lin, &usadas) in COLUNAS_USADAS.iter().enumerate() {
        for col in 0..usadas {
            if contar_opacos_celula(&img, col, lin as u32) < MIN_PIXELS_CELULA {
                vazias.push(format!("{lin}:{col}"));
            }
        }
    }
    if !vazias.is_empty() {
        erros.push(format!("células usadas vazias: {}", formatar_lista_curta(&vazias)));
    }

    // Consistência da âncora dos pés nas linhas 0, 1 e 2 (idle e run).
    let mut pes = Vec::new();
    for lin in 0..3u32 {
        for col in 0..COLUNAS_USADAS[lin as usize] {
            if let Some(y_pe) = atlas::deslocamento_pe_celula(&img, col, lin) {
                pes.push(y_pe);
            }
        }
    }
    if pes.len() >= 2 {
        let min_y = *pes.iter().min().unwrap();
        let max_y = *pes.iter().max().unwrap();
        let deriva = max_y - min_y;
        if deriva > ERRO_DERIVA_PE_PX {
            erros.push(format!(
                "âncora dos pés desalinhada nas linhas 0-2 (variação de {deriva}px, máximo {ERRO_DERIVA_PE_PX}px)"
            ));
        } else if deriva > AVISO_DERIVA_PE_PX {
            avisos.push(format!("pequena variação na âncora dos pés nas linhas 0-2 ({deriva}px)"));
        }
    }

    // Para v2 (>= 2288px): linhas 9 e 10 devem ter 16 poses não vazias e mais de 1 pose distinta.
    if h >= ALTURA_V2 {
        let mut olhar_vazias = Vec::new();
        let mut hashes = HashSet::new();
        for lin in 9..11u32 {
            for col in 0..COLUNAS {
                if contar_opacos_celula(&img, col, lin) < MIN_PIXELS_CELULA {
                    olhar_vazias.push(format!("{lin}:{col}"));
                } else {
                    hashes.insert(hash_celula(&img, col, lin));
                }
            }
        }
        if !olhar_vazias.is_empty() {
            erros.push(format!("poses de olhar (linhas 9-10) vazias: {}", formatar_lista_curta(&olhar_vazias)));
        } else if hashes.len() <= 1 {
            erros.push("linhas 9-10 (olhar 360°) têm apenas 1 pose repetida".into());
        }
    }

    // Folhas secundárias de celebração / dança.
    let mut secundarias_checadas = HashSet::new();
    if let Some(cel) = m.get("celebration").and_then(Value::as_object) {
        if let Some(arq) = cel
            .get("spritesheetPath")
            .or_else(|| cel.get("spriteSheetPath"))
            .or_else(|| cel.get("arquivo"))
            .and_then(Value::as_str)
        {
            let q = cel.get("frames").or_else(|| cel.get("quadros")).and_then(Value::as_u64).map(|x| x as u32);
            validar_folha_secundaria(pasta, "celebration", arq, q, &mut erros);
            secundarias_checadas.insert(arq.to_ascii_lowercase());
        }
    }
    if let Some(danca) = m.get("engine").and_then(|v| v.get("danca")).and_then(Value::as_object) {
        if let Some(arq) = danca.get("arquivo").and_then(Value::as_str) {
            let q = danca.get("quadros").and_then(Value::as_u64).map(|x| x as u32);
            validar_folha_secundaria(pasta, "engine.danca", arq, q, &mut erros);
            secundarias_checadas.insert(arq.to_ascii_lowercase());
        }
    }
    if !secundarias_checadas.contains("celebration.webp") && pasta.join("celebration.webp").is_file() {
        validar_folha_secundaria(pasta, "celebration.webp", "celebration.webp", None, &mut erros);
    }

    validar_thumb(pasta, &mut erros);

    // Avisos para arquivos de depuração soltos na pasta.
    if let Ok(entradas) = std::fs::read_dir(pasta) {
        for ent in entradas.flatten() {
            if let Some(nome) = ent.file_name().to_str() {
                if eh_png_depuracao(nome) {
                    avisos.push(format!("arquivo de depuração solto na pasta: {nome}"));
                }
            }
        }
    }

    let quadros_lin11 = if h == ALTURA_V2_CELEBRAR {
        (0..COLUNAS).filter(|&col| contar_opacos_celula(&img, col, 11) >= MIN_PIXELS_CELULA).count()
    } else {
        0
    };
    let ram_exibicao_kb = estimar_ram_exibicao_kb(v, quadros_lin11);
    let sufixo_lin11 = if h == ALTURA_V2_CELEBRAR { "+linha11" } else { "" };
    RelatorioValidacao {
        valido: erros.is_empty(),
        versao: Some(v),
        disco_bytes,
        ram_exibicao_kb,
        erros,
        avisos,
        info: format!("{nome_info}: v{v}{sufixo_lin11} ({w}x{h})"),
    }
}

struct StagingTemp(PathBuf);

impl StagingTemp {
    fn criar() -> Result<Self, String> {
        let base = std::env::temp_dir();
        for _ in 0..8 {
            let seq = SEQ_VAL.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
            let dir = base.join(format!("desktop-pets-val-{}-{nanos}-{seq}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("criar pasta temporária: {e}")),
            }
        }
        Err("não foi possível alocar pasta temporária exclusiva".into())
    }
}

impl Drop for StagingTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Valida uma pasta de pet OU um arquivo `.zip` (descompactando em diretório temporário com limpeza garantida).
pub fn validar_caminho(caminho: &Path) -> RelatorioValidacao {
    if caminho.is_dir() {
        return validar_pasta(caminho);
    }
    if caminho.is_file() {
        let staging = match StagingTemp::criar() {
            Ok(s) => s,
            Err(e) => {
                return RelatorioValidacao {
                    valido: false,
                    versao: None,
                    disco_bytes: 0,
                    ram_exibicao_kb: 0,
                    erros: vec![e],
                    avisos: Vec::new(),
                    info: caminho.display().to_string(),
                };
            }
        };
        if let Err(e) = importar::preparar_staging_zip(caminho, &staging.0) {
            return RelatorioValidacao {
                valido: false,
                versao: None,
                disco_bytes: 0,
                ram_exibicao_kb: 0,
                erros: vec![e],
                avisos: Vec::new(),
                info: caminho.display().to_string(),
            };
        }
        return validar_pasta(&staging.0);
    }
    RelatorioValidacao {
        valido: false,
        versao: None,
        disco_bytes: 0,
        ram_exibicao_kb: 0,
        erros: vec![format!("caminho não encontrado: {}", caminho.display())],
        avisos: Vec::new(),
        info: caminho.display().to_string(),
    }
}

/// CLI interface (`desktop-pets validate-pet <path> [--json]`). Returns 0 valid, 1 invalid, 2 usage error.
pub fn executar_cli(args: &[String]) -> i32 {
    let mut caminho: Option<&str> = None;
    let mut json = false;
    let mut fim_opcoes = false;
    for arg in args {
        if !fim_opcoes && arg == "--" {
            fim_opcoes = true;
        } else if !fim_opcoes && arg == "--json" {
            json = true;
        } else if !fim_opcoes && arg.starts_with('-') {
            eprintln!("Usage: desktop-pets validate-pet <folder-or-zip> [--json]");
            return 2;
        } else if caminho.is_none() {
            caminho = Some(arg.as_str());
        } else {
            eprintln!("Usage: desktop-pets validate-pet <folder-or-zip> [--json]");
            return 2;
        }
    }
    let Some(caminho) = caminho else {
        eprintln!("Usage: desktop-pets validate-pet <folder-or-zip> [--json]");
        return 2;
    };
    let rel = validar_caminho(Path::new(caminho));
    if json {
        println!("{}", serde_json::to_string_pretty(&rel).unwrap_or_else(|_| "{}".into()));
    } else {
        println!("{}  {}", if rel.valido { "OK" } else { "ERRO" }, rel.info);
        for e in &rel.erros {
            println!("  [erro] {e}");
        }
        for a in &rel.avisos {
            println!("  [aviso] {a}");
        }
    }
    if rel.valido { 0 } else { 1 }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::importar::testes_aux::{criar_zip, folha_valida, png_bytes};
    use crate::teste_util::pasta_temp;
    use image::Rgba;

    #[test]
    fn valida_v1_correto() {
        let p = pasta_temp("val-v1");
        folha_valida(9).save(p.join("sheet.webp")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"demo-bot","displayName":"Demo Bot","spritesheetPath":"sheet.webp"}"#).unwrap();
        let r = validar_pasta(&p);
        assert!(r.valido, "erros: {:?}", r.erros);
        assert_eq!(r.versao, Some(1));
        assert!(r.disco_bytes > 0);
        assert_eq!(r.ram_exibicao_kb, 1911);
        assert!(r.avisos.is_empty(), "avisos: {:?}", r.avisos);
    }

    #[test]
    fn valida_v2_correto_com_olhar_360() {
        let p = pasta_temp("val-v2");
        folha_valida(11).save(p.join("sheet.webp")).unwrap();
        std::fs::write(
            p.join("pet.json"),
            r#"{"id":"demo-orb","displayName":"Demo Orb","spriteVersionNumber":2,"spritesheetPath":"sheet.webp"}"#,
        )
        .unwrap();
        let r = validar_pasta(&p);
        assert!(r.valido, "erros: {:?}", r.erros);
        assert_eq!(r.versao, Some(2));
        assert_eq!(r.ram_exibicao_kb, 2535);
        assert!(r.avisos.is_empty(), "avisos: {:?}", r.avisos);
    }

    #[test]
    fn avisa_quando_spritesheet_e_png() {
        let p = pasta_temp("val-png-aviso");
        folha_valida(9).save(p.join("sheet.png")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"demo-bot","displayName":"Demo Bot","spritesheetPath":"sheet.png"}"#).unwrap();
        let r = validar_pasta(&p);
        assert!(r.valido, "erros: {:?}", r.erros);
        assert!(r.avisos.iter().any(|a| a.contains(".png") && a.contains(".webp")), "{:?}", r.avisos);
    }

    #[test]
    fn valida_thumb_webp_e_rejeita_dimensao_ou_tamanho() {
        let p = pasta_temp("val-thumb-ok");
        folha_valida(9).save(p.join("sheet.webp")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"ok","displayName":"OK","spritesheetPath":"sheet.webp"}"#).unwrap();
        RgbaImage::from_pixel(64, 64, Rgba([10, 200, 30, 255])).save(p.join("thumb.webp")).unwrap();
        let r = validar_pasta(&p);
        assert!(r.valido, "erros: {:?}", r.erros);
        assert!(r.avisos.is_empty(), "avisos: {:?}", r.avisos);

        let p_dim = pasta_temp("val-thumb-dim");
        folha_valida(9).save(p_dim.join("sheet.webp")).unwrap();
        std::fs::write(p_dim.join("pet.json"), r#"{"id":"d","displayName":"D","spritesheetPath":"sheet.webp"}"#).unwrap();
        RgbaImage::from_pixel(129, 64, Rgba([10, 200, 30, 255])).save(p_dim.join("thumb.webp")).unwrap();
        let r_dim = validar_pasta(&p_dim);
        assert!(!r_dim.valido);
        assert!(r_dim.erros.iter().any(|e| e.contains("thumb.webp") && e.contains("129x64")), "{:?}", r_dim.erros);

        let p_corrompido = pasta_temp("val-thumb-lixo");
        folha_valida(9).save(p_corrompido.join("sheet.webp")).unwrap();
        std::fs::write(p_corrompido.join("pet.json"), r#"{"id":"c","displayName":"C","spritesheetPath":"sheet.webp"}"#).unwrap();
        std::fs::write(p_corrompido.join("thumb.webp"), vec![0u8; 70 * 1024]).unwrap();
        let r_cor = validar_pasta(&p_corrompido);
        assert!(!r_cor.valido);
        assert!(r_cor.erros.iter().any(|e| e.contains("64 KiB")), "{:?}", r_cor.erros);
        assert!(r_cor.erros.iter().any(|e| e.contains("ilegível")), "{:?}", r_cor.erros);
    }

    #[test]
    fn budget_disco_avisa_acima_de_2_5_mib_e_rejeita_acima_de_8_mib() {
        let ruidosa = |semente_init: u64, y_inicio: u32| {
            let mut img = folha_valida(9);
            let mut s = semente_init;
            for y in y_inicio..ALTURA_V1 {
                let ly = y % CELULA_A;
                if !(15..195).contains(&ly) {
                    continue;
                }
                for x in 0..LARGURA_FOLHA {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    let a = ((s >> 24) as u8) | 0x80;
                    img.put_pixel(x, y, Rgba([(s & 0xff) as u8, ((s >> 8) & 0xff) as u8, ((s >> 16) & 0xff) as u8, a]));
                }
            }
            img
        };

        let p_aviso = pasta_temp("val-folha-grande");
        ruidosa(1, 1000).save(p_aviso.join("sheet.webp")).unwrap();
        let bytes_aviso = std::fs::metadata(p_aviso.join("sheet.webp")).unwrap().len();
        assert!(bytes_aviso > AVISO_FOLHA_BYTES && bytes_aviso <= ERRO_FOLHA_BYTES, "bytes_aviso={bytes_aviso}");
        std::fs::write(p_aviso.join("pet.json"), r#"{"id":"g","displayName":"G","spritesheetPath":"sheet.webp"}"#).unwrap();
        let r_aviso = validar_pasta(&p_aviso);
        assert!(r_aviso.valido, "erros: {:?}", r_aviso.erros);
        assert!(r_aviso.avisos.iter().any(|a| a.contains("2.5 MiB")), "{:?}", r_aviso.avisos);

        let p_erro = pasta_temp("val-folha-enorme");
        ruidosa(2, 0).save(p_erro.join("sheet.webp")).unwrap();
        let bytes_erro = std::fs::metadata(p_erro.join("sheet.webp")).unwrap().len();
        assert!(bytes_erro > ERRO_FOLHA_BYTES, "bytes_erro={bytes_erro}");
        std::fs::write(p_erro.join("pet.json"), r#"{"id":"e","displayName":"E","spritesheetPath":"sheet.webp"}"#).unwrap();
        let r_erro = validar_pasta(&p_erro);
        assert!(!r_erro.valido);
        assert!(r_erro.erros.iter().any(|e| e.contains("8 MiB")), "{:?}", r_erro.erros);
    }

    #[test]
    fn rejeita_fundo_totalmente_opaco() {
        let p = pasta_temp("val-opaco");
        RgbaImage::from_pixel(1536, 1872, Rgba([10, 20, 30, 255])).save(p.join("sheet.png")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"x","displayName":"X","spritesheetPath":"sheet.png"}"#).unwrap();
        let r = validar_pasta(&p);
        assert!(!r.valido);
        assert!(r.erros.iter().any(|e| e.contains("transparência")), "{:?}", r.erros);
    }

    #[test]
    fn rejeita_desalinhamento_da_ancora_dos_pes() {
        let p = pasta_temp("val-pes");
        let mut img = folha_valida(9);
        // Apaga o bloco da célula (1, 0) e redesenha 30px mais alto (deriva > 12px).
        for y in 0..CELULA_A {
            for x in CELULA_L..2 * CELULA_L {
                img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        for dy in 0..42 {
            for dx in 0..32 {
                img.put_pixel(CELULA_L + 80 + dx, 120 + dy, Rgba([255, 0, 0, 255]));
            }
        }
        img.save(p.join("sheet.png")).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"x","displayName":"X","spritesheetPath":"sheet.png"}"#).unwrap();
        let r = validar_pasta(&p);
        assert!(!r.valido);
        assert!(r.erros.iter().any(|e| e.contains("pés")), "{:?}", r.erros);
    }

    #[test]
    fn rejeita_v2_com_olhar_vazio() {
        let p = pasta_temp("val-v2-vazio");
        let mut img = folha_valida(11);
        // Zera a linha 9 inteira.
        for y in 9 * CELULA_A..10 * CELULA_A {
            for x in 0..LARGURA_FOLHA {
                img.put_pixel(x, y, Rgba([0, 0, 0, 0]));
            }
        }
        img.save(p.join("sheet.png")).unwrap();
        std::fs::write(
            p.join("pet.json"),
            r#"{"id":"x","displayName":"X","spriteVersionNumber":2,"spritesheetPath":"sheet.png"}"#,
        )
        .unwrap();
        let r = validar_pasta(&p);
        assert!(!r.valido);
        assert!(r.erros.iter().any(|e| e.contains("linhas 9-10")), "{:?}", r.erros);
    }

    #[test]
    fn valida_zip_e_rejeita_zip_slip() {
        let raiz = pasta_temp("val-zip");
        let bom = raiz.join("bom.zip");
        let zip_ok = criar_zip(&[
            ("pet.json", br#"{"id":"ok","displayName":"OK","spritesheetPath":"sheet.png"}"#, true),
            ("sheet.png", &png_bytes(&folha_valida(9)), true),
        ]);
        std::fs::write(&bom, zip_ok).unwrap();
        let r_ok = validar_caminho(&bom);
        assert!(r_ok.valido, "erros: {:?}", r_ok.erros);

        let mal = raiz.join("mal.zip");
        std::fs::write(&mal, criar_zip(&[("../fora.txt", b"x", false)])).unwrap();
        let r_mal = validar_caminho(&mal);
        assert!(!r_mal.valido);
        assert!(r_mal.erros.iter().any(|e| e.contains("Zip-Slip") || e.contains("travessia")), "{:?}", r_mal.erros);
    }

    #[test]
    fn rejeita_cabecalho_imagem_gigante_sem_decodificar() {
        let p = pasta_temp("val-cwe409");
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(b"IHDR");
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32fast::hash(&ihdr).to_be_bytes());
        let idat = b"IDAT\x78\x9c\x03\x00\x00\x00\x00\x01";
        png.extend_from_slice(&8u32.to_be_bytes());
        png.extend_from_slice(idat);
        png.extend_from_slice(&crc32fast::hash(idat).to_be_bytes());
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&crc32fast::hash(b"IEND").to_be_bytes());
        std::fs::write(p.join("sheet.png"), png).unwrap();
        std::fs::write(p.join("pet.json"), r#"{"id":"x","displayName":"X","spritesheetPath":"sheet.png"}"#).unwrap();

        let r = validar_pasta(&p);
        assert!(!r.valido);
        assert!(r.erros.iter().any(|e| e.contains("100000x100000")), "{:?}", r.erros);
    }

    #[test]
    fn cli_suporta_separador_duplo_hifen() {
        let raiz = pasta_temp("val-cli-sep");
        let pasta_hifen = raiz.join("-estranho");
        std::fs::create_dir_all(&pasta_hifen).unwrap();
        folha_valida(9).save(pasta_hifen.join("sheet.webp")).unwrap();
        std::fs::write(
            pasta_hifen.join("pet.json"),
            r#"{"id":"ok","displayName":"OK","spritesheetPath":"sheet.webp"}"#,
        )
        .unwrap();

        let old = std::env::current_dir().unwrap();
        std::env::set_current_dir(&raiz).unwrap();
        let args = vec!["--json".to_string(), "--".to_string(), "-estranho".to_string()];
        let code = executar_cli(&args);
        std::env::set_current_dir(old).unwrap();
        assert_eq!(code, 0);
    }
}
