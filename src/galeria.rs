//! "Select entity" window: HD thumbnail grid with search, rendered at native DPI (Per-Monitor V2).
//! Cores seguem o tema claro/escuro do Windows (ver `tema::escuro_do_sistema`).
//! Passar o mouse sobre um cartão troca a miniatura estática por uma prévia animada (a dança, se o pet
//! tiver uma, senão o aceno) carregada sob demanda na escala física exata do cartão.
use crate::atlas::{self, Anim, Quadro, CELULA_A, CELULA_L};
use crate::catalogo::{self, Categoria, Item};
use crate::config::MAX_PETS;
use crate::especial;
use crate::importar;
use crate::sistema::{self, w, Area};
use crate::tema;
use image::RgbaImage;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;
use windows_sys::Win32::Foundation::{FreeLibrary, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static CLASSE_GALERIA: Once = Once::new();

const WM_MINIATURAS_PRONTAS: u32 = WM_APP + 10;
const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETCUEBANNER: u32 = 0x1501;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const EN_CHANGE: u32 = 0x0300;
const ID_BUSCA: usize = 10;

const ID_TIMER_PREVIA: usize = 1;
const INTERVALO_PREVIA_MS: u32 = 33;
const ID_TIMER_TOAST: usize = 2;
const DURACAO_TOAST_MS: u32 = 3500;
/// A linha de aceno tem só 4 quadros; nesse fps o gesto inteiro dura 1s (mesma cadência do pet de verdade).
const FPS_PREVIA_ACENO: f32 = 2.5;
const CAPACIDADE_CACHE_PREVIA: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutGaleria {
    dpi: u32,
    colunas: i32,
    linhas_visiveis: i32,
    cartao_l: i32,
    cartao_a: i32,
    espaco: i32,
    margem: i32,
    scrollbar_l: i32,
    scrollbar_gap: i32,
    party_topo: i32,
    party_a: i32,
    party_rotulo_l: i32,
    party_slot_espaco: i32,
    busca_topo: i32,
    busca_a: i32,
    importar_l: i32,
    abas_topo: i32,
    abas_a: i32,
    abas_espaco: i32,
    topo_grade: i32,
    tarja_cartucho: i32,
    nome_a: i32,
    borda_atual: i32,
    borda_foco: i32,
    raio_cartao: i32,
    raio_controle: i32,
    mini_l: u32,
    mini_a: u32,
    fonte_px: i32,
    fonte_titulo_px: i32,
    largura: i32,
    altura_grade: i32,
    altura: i32,
}

impl LayoutGaleria {
    fn esc_para(dpi: u32, base: i32) -> i32 {
        let f = dpi.clamp(96, 384) as f32 / 96.0;
        ((base as f32 * f).round() as i32).max(1)
    }

    fn esc(&self, base: i32) -> i32 {
        Self::esc_para(self.dpi, base)
    }

    fn para_dpi(dpi: u32, max_largura: i32, max_altura: i32) -> Self {
        let dpi = dpi.clamp(96, 384);
        let f = dpi as f32 / 96.0;
        let esc = |base: i32| ((base as f32 * f).round() as i32).max(1);

        let cartao_l = esc(122);
        let cartao_a = esc(142);
        let espaco = esc(8);
        let margem = esc(14);
        let scrollbar_l = esc(8);
        let scrollbar_gap = esc(12);
        let party_topo = margem;
        let party_a = esc(36);
        let party_rotulo_l = esc(172);
        let party_slot_espaco = esc(6);
        let busca_topo = party_topo + party_a + esc(8);
        let busca_a = esc(30);
        let importar_l = esc(96);
        let abas_topo = busca_topo + busca_a + esc(8);
        let abas_a = esc(28);
        let abas_espaco = esc(5);
        let topo_grade = abas_topo + abas_a + esc(10);
        let tarja_cartucho = esc(3).max(2);
        let nome_a = esc(33);
        let borda_atual = esc(3).max(2);
        let borda_foco = esc(2).max(2);
        let raio_cartao = esc(6).max(3);
        let raio_controle = esc(4).max(2);
        let fonte_px = esc(14);
        let fonte_titulo_px = fonte_px;

        let esc_previa = (0.5 * f).clamp(0.5, 1.0);
        let max_mini_l = (cartao_l - 4).max(1);
        let max_mini_a = (cartao_a - tarja_cartucho - nome_a - 2).max(1);
        let mini_l = ((CELULA_L as f32 * esc_previa).round() as i32).clamp(1, max_mini_l) as u32;
        let mini_a = ((CELULA_A as f32 * esc_previa).round() as i32).clamp(1, max_mini_a) as u32;

        let mut colunas = 6;
        while colunas > 4
            && (2 * margem + colunas * cartao_l + (colunas - 1) * espaco + scrollbar_gap + esc(32)) > max_largura
        {
            colunas -= 1;
        }
        let chrome_est = esc(44);
        let mut linhas_visiveis = 4;
        while linhas_visiveis > 2
            && (topo_grade + linhas_visiveis * (cartao_a + espaco) - espaco + margem + chrome_est) > max_altura
        {
            linhas_visiveis -= 1;
        }

        let largura = 2 * margem + colunas * cartao_l + (colunas - 1) * espaco + scrollbar_gap;
        let altura_grade = linhas_visiveis * (cartao_a + espaco) - espaco;
        let altura = topo_grade + altura_grade + margem;

        Self {
            dpi,
            colunas,
            linhas_visiveis,
            cartao_l,
            cartao_a,
            espaco,
            margem,
            scrollbar_l,
            scrollbar_gap,
            party_topo,
            party_a,
            party_rotulo_l,
            party_slot_espaco,
            busca_topo,
            busca_a,
            importar_l,
            abas_topo,
            abas_a,
            abas_espaco,
            topo_grade,
            tarja_cartucho,
            nome_a,
            borda_atual,
            borda_foco,
            raio_cartao,
            raio_controle,
            mini_l,
            mini_a,
            fonte_px,
            fonte_titulo_px,
            largura,
            altura_grade,
            altura,
        }
    }

    fn escala_previa(&self) -> f32 {
        (0.5 * self.dpi as f32 / 96.0).clamp(0.5, 1.0)
    }
}

/// Paleta da galeria: cores em BGR (a superfície é BGRA) e COLORREF (0x00BBGGRR) para o texto.
struct Paleta {
    fundo: [u8; 3],
    painel: [u8; 3],
    cartao: [u8; 3],
    cartao_sob_mouse: [u8; 3],
    cartao_atual: [u8; 3],
    borda: [u8; 3],
    borda_busca: [u8; 3],
    destaque_ativo: [u8; 3],
    foco: [u8; 3],
    aba: [u8; 3],
    aba_ativa: [u8; 3],
    aba_texto_ativo: u32,
    texto: u32,
    texto_fraco: u32,
    busca_fundo: u32,
    busca_fundo_bgr: [u8; 3],
    busca_texto: u32,
    scroll_trilho: [u8; 3],
    scroll_polegar: [u8; 3],
    scroll_polegar_hover: [u8; 3],
    toast_ok_fundo: [u8; 3],
    toast_ok_borda: [u8; 3],
    toast_ok_texto: u32,
    toast_erro_fundo: [u8; 3],
    toast_erro_borda: [u8; 3],
    toast_erro_texto: u32,
}

const CLARA: Paleta = Paleta {
    fundo: [0xFF, 0xF3, 0xF5],               // #F5F3FF
    painel: [0xFE, 0xE9, 0xED],              // #EDE9FE
    cartao: [0xFF, 0xFF, 0xFF],              // #FFFFFF
    cartao_sob_mouse: [0xFF, 0xF5, 0xFA],    // #FAF5FF
    cartao_atual: [0xFE, 0xE9, 0xED],        // #EDE9FE
    borda: [0xF8, 0xC7, 0xD1],               // #D1C7F8
    borda_busca: [0xFA, 0x8B, 0xA7],         // #A78BFA
    destaque_ativo: [0xED, 0x3A, 0x7C],      // #7C3AED
    foco: [0xB6, 0x21, 0x5B],                // #5B21B6
    aba: [0xFE, 0xE9, 0xED],                 // #EDE9FE
    aba_ativa: [0xED, 0x3A, 0x7C],           // #7C3AED (5.74:1 com #FFFFFF)
    aba_texto_ativo: 0x00FF_FFFF,            // #FFFFFF
    texto: 0x004B_1B1E,                      // #1E1B4B
    texto_fraco: 0x0078_555B,                // #5B5578 (>= 5.8:1 em #EDE9FE)
    busca_fundo: 0x00FF_FFFF,                // #FFFFFF
    busca_fundo_bgr: [0xFF, 0xFF, 0xFF],
    busca_texto: 0x004B_1B1E,                // #1E1B4B
    scroll_trilho: [0xFE, 0xE9, 0xED],       // #EDE9FE
    scroll_polegar: [0xFA, 0x8B, 0xA7],      // #A78BFA
    scroll_polegar_hover: [0xED, 0x3A, 0x7C],// #7C3AED
    toast_ok_fundo: [0xEC, 0xFD, 0xDC],      // #DCFDEC
    toast_ok_borda: [0x3D, 0x80, 0x15],      // #15803D
    toast_ok_texto: 0x002B_5314,             // #14532B
    toast_erro_fundo: [0xE2, 0xE2, 0xFE],    // #FEE2E2
    toast_erro_borda: [0x26, 0x26, 0xDC],    // #DC2626
    toast_erro_texto: 0x001D_1D7F,           // #7F1D1D
};

const ESCURA: Paleta = Paleta {
    fundo: [0x22, 0x15, 0x17],               // #171522
    painel: [0x2E, 0x1B, 0x1E],              // #1E1B2E
    cartao: [0x36, 0x20, 0x23],              // #232036
    cartao_sob_mouse: [0x45, 0x29, 0x2D],    // #2D2945
    cartao_atual: [0x4C, 0x26, 0x32],        // #32264C
    borda: [0x60, 0x3F, 0x4A],               // #4A3F60
    borda_busca: [0x8C, 0x5E, 0x6D],         // #6D5E8C
    destaque_ativo: [0xF7, 0x55, 0xA8],      // #A855F7
    foco: [0xFD, 0xB5, 0xC4],                // #C4B5FD
    aba: [0x36, 0x20, 0x23],                 // #232036
    aba_ativa: [0xED, 0x3A, 0x7C],           // #7C3AED (5.74:1 com #FFFFFF)
    aba_texto_ativo: 0x00FF_FFFF,            // #FFFFFF
    texto: 0x00FF_F3F5,                      // #F5F3FF
    texto_fraco: 0x00CE_B0B8,                // #B8B0CE (>= 7.2:1 em #232036)
    busca_fundo: 0x0036_2023,                // #232036
    busca_fundo_bgr: [0x36, 0x20, 0x23],
    busca_texto: 0x00FF_F3F5,                // #F5F3FF
    scroll_trilho: [0x2E, 0x1B, 0x1E],       // #1E1B2E
    scroll_polegar: [0x8C, 0x5E, 0x6D],      // #6D5E8C
    scroll_polegar_hover: [0xF7, 0x55, 0xA8],// #A855F7
    toast_ok_fundo: [0x28, 0x3F, 0x14],      // #143F28
    toast_ok_borda: [0x80, 0xDE, 0x4A],      // #4ADE80
    toast_ok_texto: 0x00DC_FCE7,             // #E7FCDC
    toast_erro_fundo: [0x1E, 0x1D, 0x4C],    // #4C1D1E
    toast_erro_borda: [0xA5, 0xA5, 0xFC],    // #FCA5A5
    toast_erro_texto: 0x00E2_E2FE,           // #FEE2E2
};

fn cor_universo(cat: Categoria) -> [u8; 3] {
    match cat {
        Categoria::Geometric => [0xF6, 0x5C, 0x8B],
        Categoria::Robots => [0xEE, 0xD3, 0x22],
        Categoria::Minimal => [0x5E, 0xC5, 0x22],
        Categoria::Abstract => [0x0B, 0x9E, 0xF5],
        Categoria::Custom | Categoria::Todos => [0xB8, 0xA3, 0x94],
    }
}

fn paleta(escuro: bool) -> &'static Paleta {
    if escuro {
        &ESCURA
    } else {
        &CLARA
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultadoGaleria {
    Escolhido(String),
    RemoverDaParty(usize),
    AdicionarNaParty,
    MinimizadoParaBandeja,
    Fechado,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ZonaFoco {
    Busca,
    Abas,
    Grade,
    Party,
}

impl ZonaFoco {
    fn proxima(self, reverso: bool) -> Self {
        match (self, reverso) {
            (ZonaFoco::Busca, false) => ZonaFoco::Abas,
            (ZonaFoco::Abas, false) => ZonaFoco::Grade,
            (ZonaFoco::Grade, false) => ZonaFoco::Party,
            (ZonaFoco::Party, false) => ZonaFoco::Busca,
            (ZonaFoco::Busca, true) => ZonaFoco::Party,
            (ZonaFoco::Party, true) => ZonaFoco::Grade,
            (ZonaFoco::Grade, true) => ZonaFoco::Abas,
            (ZonaFoco::Abas, true) => ZonaFoco::Busca,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeclaNav {
    Esquerda,
    Direita,
    Cima,
    Baixo,
    Inicio,
    Fim,
    PaginaAcima,
    PaginaAbaixo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AcaoParty {
    Focar(usize),
    Remover(usize),
    Adicionar,
}

/// O que mostrar animado sob o mouse: a dança do pet, se ele tiver uma, senão os 4 quadros do aceno.
enum QuadrosPrevia {
    Aceno(Vec<Quadro>),
    Danca(Vec<Quadro>, f32),
}

struct Previa {
    indice_item: usize,
    t0: Instant,
    dados: Arc<QuadrosPrevia>,
}

impl Previa {
    fn quadro(&self) -> &Quadro {
        let t = self.t0.elapsed().as_secs_f32();
        match &*self.dados {
            QuadrosPrevia::Aceno(quadros) => &quadros[(t * FPS_PREVIA_ACENO) as usize % quadros.len()],
            QuadrosPrevia::Danca(quadros, fps) => &quadros[(t * fps) as usize % quadros.len()],
        }
    }
}

struct CachePrevias<T> {
    capacidade: usize,
    entradas: Vec<(String, T)>,
}

impl<T: Clone> CachePrevias<T> {
    fn novo(capacidade: usize) -> Self {
        Self { capacidade: capacidade.max(1), entradas: Vec::new() }
    }

    fn obter(&mut self, chave: &str) -> Option<T> {
        let pos = self.entradas.iter().position(|(k, _)| k == chave)?;
        let item = self.entradas.remove(pos);
        let val = item.1.clone();
        self.entradas.push(item);
        Some(val)
    }

    fn inserir(&mut self, chave: String, valor: T) {
        if let Some(pos) = self.entradas.iter().position(|(k, _)| k == &chave) {
            self.entradas.remove(pos);
        } else if self.entradas.len() >= self.capacidade {
            self.entradas.remove(0);
        }
        self.entradas.push((chave, valor));
    }

    fn remover(&mut self, chave: &str) {
        if let Some(pos) = self.entradas.iter().position(|(k, _)| k == chave) {
            self.entradas.remove(pos);
        }
    }

    fn limpar(&mut self) {
        self.entradas.clear();
    }
}

/// Carrega a animação de prévia do pet `item` (dança ou apenas a linha de aceno) na escala física atual.
fn carregar_quadros_previa(
    pastas: &Path,
    cache_atlas: &Path,
    item: &Item,
    escala_previa: f32,
) -> Option<Arc<QuadrosPrevia>> {
    let pasta = pastas.join(&item.id);
    let dados = if item.danca {
        let info = especial::info_danca(&pasta)?;
        let quadros = especial::carregar_danca(&pasta, &info, escala_previa).ok()?;
        if quadros.is_empty() {
            return None;
        }
        QuadrosPrevia::Danca(quadros, info.fps)
    } else {
        let quadros = atlas::carregar_linha(&pasta, Some(cache_atlas), Anim::Acenar, escala_previa).ok()?;
        if quadros.is_empty() {
            return None;
        }
        QuadrosPrevia::Aceno(quadros)
    };
    Some(Arc::new(dados))
}

struct Toast {
    texto: String,
    erro: bool,
}

struct SuperficieGaleria {
    dc: HDC,
    bmp: HBITMAP,
    bmp_antigo: HGDIOBJ,
    bits: *mut u8,
    largura: i32,
    altura: i32,
}

impl SuperficieGaleria {
    unsafe fn criar(largura: i32, altura: i32) -> Option<SuperficieGaleria> {
        let tela = GetDC(null_mut());
        let dc = CreateCompatibleDC(tela);
        ReleaseDC(null_mut(), tela);
        if dc.is_null() {
            return None;
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = largura;
        bi.bmiHeader.biHeight = -altura;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut c_void = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            DeleteDC(dc);
            return None;
        }
        let bmp_antigo = SelectObject(dc, bmp);
        Some(SuperficieGaleria { dc, bmp, bmp_antigo, bits: bits as *mut u8, largura, altura })
    }
}

impl Drop for SuperficieGaleria {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.bmp_antigo);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

struct Estado {
    layout: LayoutGaleria,
    itens: Vec<Item>,
    minis: Vec<Option<RgbaImage>>,
    visiveis: Vec<usize>,
    categoria: Categoria,
    texto_busca: String,
    zona: ZonaFoco,
    focado: Option<usize>,
    slot_focado: usize,
    aba_sob_mouse: Option<Categoria>,
    slot_sob_mouse: Option<usize>,
    slot_fechar_sob_mouse: Option<usize>,
    btn_limpar_busca_sob_mouse: bool,
    btn_importar_sob_mouse: bool,
    btn_limpar_filtros_sob_mouse: bool,
    thumb_sob_mouse: bool,
    arrastando_scroll: Option<i32>,
    acum_roda: i32,
    rastreando_saida: bool,
    atual: String,
    ativos: Vec<String>,
    rolagem: i32,
    sob_mouse: Option<usize>,
    acao: Option<ResultadoGaleria>,
    busca: HWND,
    busca_focada: bool,
    fonte: HFONT,
    fonte_bold: HFONT,
    escuro: bool,
    pincel_busca: HBRUSH,
    pastas: PathBuf,
    cache_mini: PathBuf,
    cache_atlas: PathBuf,
    minimizar_para_bandeja: bool,
    minimizado_bandeja: bool,
    superficie: SuperficieGaleria,
    previa: Option<Previa>,
    cache_previas: CachePrevias<Arc<QuadrosPrevia>>,
    toast: Option<Toast>,
    worker_geracao: u64,
    worker_cancelar: Arc<AtomicBool>,
    worker_fila: Arc<Mutex<Vec<(usize, RgbaImage)>>>,
}

fn retangulo_slot_party(layout: &LayoutGaleria, indice: usize) -> RECT {
    let x0 = layout.margem + layout.party_rotulo_l;
    let total = MAX_PETS as i32;
    let area_l = layout.largura - layout.margem - x0 - 4 - (total - 1) * layout.party_slot_espaco;
    let slot_l = area_l / total;
    let x = x0 + indice as i32 * (slot_l + layout.party_slot_espaco);
    RECT {
        left: x,
        top: layout.party_topo + 4,
        right: x + slot_l,
        bottom: layout.party_topo + layout.party_a - 4,
    }
}

fn retangulo_fechar_slot_party(layout: &LayoutGaleria, indice: usize) -> RECT {
    let r = retangulo_slot_party(layout, indice);
    let btn_l = layout.esc(18).min(((r.right - r.left) / 3).max(12));
    let pad = layout.esc(2);
    RECT {
        left: r.right - btn_l - pad,
        top: r.top + pad,
        right: r.right - pad,
        bottom: r.bottom - pad,
    }
}

fn slot_party_no_ponto(layout: &LayoutGaleria, x: i32, y: i32) -> Option<usize> {
    if !(layout.party_topo + 4..layout.party_topo + layout.party_a - 4).contains(&y) {
        return None;
    }
    for i in 0..MAX_PETS {
        let r = retangulo_slot_party(layout, i);
        if x >= r.left && x < r.right {
            return Some(i);
        }
    }
    None
}

fn ponto_em_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn hit_test_party(layout: &LayoutGaleria, ativos_len: usize, x: i32, y: i32) -> Option<AcaoParty> {
    let slot = slot_party_no_ponto(layout, x, y)?;
    if slot < ativos_len {
        if ativos_len > 1 && ponto_em_rect(retangulo_fechar_slot_party(layout, slot), x, y) {
            return Some(AcaoParty::Remover(slot));
        }
        Some(AcaoParty::Focar(slot))
    } else {
        Some(AcaoParty::Adicionar)
    }
}

fn retangulo_btn_importar(layout: &LayoutGaleria) -> RECT {
    let right = layout.largura - layout.margem;
    RECT {
        left: right - layout.importar_l,
        top: layout.busca_topo,
        right,
        bottom: layout.busca_topo + layout.busca_a,
    }
}

fn retangulo_container_busca(layout: &LayoutGaleria) -> RECT {
    let btn = retangulo_btn_importar(layout);
    RECT {
        left: layout.margem,
        top: layout.busca_topo,
        right: btn.left - layout.esc(8),
        bottom: layout.busca_topo + layout.busca_a,
    }
}

fn retangulo_limpar_busca(layout: &LayoutGaleria) -> RECT {
    let c = retangulo_container_busca(layout);
    let pad = layout.esc(2);
    let btn_l = layout.esc(24);
    RECT {
        left: c.right - btn_l - pad,
        top: c.top + pad,
        right: c.right - pad,
        bottom: c.bottom - pad,
    }
}

fn retangulo_edit_busca(layout: &LayoutGaleria) -> (i32, i32, i32, i32) {
    let c = retangulo_container_busca(layout);
    let x = c.left + layout.esc(26);
    let h = (layout.fonte_px + layout.esc(4)).min(layout.busca_a - layout.esc(4)).max(12);
    let y = layout.busca_topo + (layout.busca_a - h) / 2;
    let l = (retangulo_limpar_busca(layout).left - layout.esc(2) - x).max(40);
    (x, y, l, h)
}

fn retangulo_limpar_filtros(layout: &LayoutGaleria) -> RECT {
    let btn_l = layout.esc(136);
    let btn_a = layout.esc(30);
    let cx = layout.largura / 2;
    let top = layout.topo_grade + layout.esc(86);
    RECT { left: cx - btn_l / 2, top, right: cx + btn_l / 2, bottom: top + btn_a }
}

fn retangulo_toast(layout: &LayoutGaleria) -> RECT {
    let toast_l = (layout.largura - 4 * layout.margem).min(layout.esc(520));
    let toast_a = layout.esc(34);
    let left = (layout.largura - toast_l) / 2;
    let bottom = layout.topo_grade + layout.altura_grade - layout.esc(8);
    RECT { left, top: bottom - toast_a, right: left + toast_l, bottom }
}

fn retangulo_trilho_scroll(layout: &LayoutGaleria) -> RECT {
    let right = layout.largura - layout.esc(4);
    RECT {
        left: right - layout.scrollbar_l,
        top: layout.topo_grade,
        right,
        bottom: layout.topo_grade + layout.altura_grade,
    }
}

fn metricas_scroll(layout: &LayoutGaleria, total_itens: usize, rolagem: i32) -> Option<(RECT, RECT, i32)> {
    let max = rolagem_maxima(layout, total_itens);
    if max <= 0 {
        return None;
    }
    let trilho = retangulo_trilho_scroll(layout);
    let altura_trilho = trilho.bottom - trilho.top;
    let altura_conteudo = altura_trilho + max;
    let thumb_a = ((altura_trilho as f32 * altura_trilho as f32 / altura_conteudo as f32).round() as i32)
        .clamp(layout.esc(24), altura_trilho);
    let livre = (altura_trilho - thumb_a).max(1);
    let rol = rolagem.clamp(0, max);
    let thumb_y = trilho.top + ((rol as f32 / max as f32) * livre as f32).round() as i32;
    let thumb = RECT { left: trilho.left, top: thumb_y, right: trilho.right, bottom: thumb_y + thumb_a };
    Some((trilho, thumb, max))
}

fn thumb_y_para_rolagem(layout: &LayoutGaleria, thumb_top: i32, thumb_a: i32, max: i32) -> i32 {
    let trilho = retangulo_trilho_scroll(layout);
    let livre = ((trilho.bottom - trilho.top) - thumb_a).max(1);
    let rel = (thumb_top - trilho.top).clamp(0, livre);
    ((rel as f32 / livre as f32) * max as f32).round() as i32
}

fn rotulo_aba(itens: &[Item], cat: Categoria) -> String {
    let qtd = if cat == Categoria::Todos {
        itens.len()
    } else {
        itens.iter().filter(|it| it.categoria == cat).count()
    };
    format!("{} ({qtd})", cat.rotulo())
}

fn retangulo_aba(layout: &LayoutGaleria, indice: usize) -> RECT {
    let n = Categoria::TODOS.len() as i32;
    let area_l = layout.largura - 2 * layout.margem - (n - 1) * layout.abas_espaco;
    let aba_l = area_l / n;
    let x = layout.margem + indice as i32 * (aba_l + layout.abas_espaco);
    RECT { left: x, top: layout.abas_topo, right: x + aba_l, bottom: layout.abas_topo + layout.abas_a }
}

fn aba_no_ponto(layout: &LayoutGaleria, x: i32, y: i32) -> Option<Categoria> {
    if y < layout.abas_topo || y >= layout.abas_topo + layout.abas_a {
        return None;
    }
    for (i, &cat) in Categoria::TODOS.iter().enumerate() {
        let r = retangulo_aba(layout, i);
        if x >= r.left && x < r.right {
            return Some(cat);
        }
    }
    None
}

/// Posição (relativa à grade) do cartão na ordem `i`.
fn posicao(layout: &LayoutGaleria, i: usize) -> (i32, i32) {
    let (lin, col) = (i as i32 / layout.colunas, i as i32 % layout.colunas);
    (layout.margem + col * (layout.cartao_l + layout.espaco), lin * (layout.cartao_a + layout.espaco))
}

/// Qual cartão (ordem na lista filtrada) está sob o ponto da área cliente.
fn cartao_no_ponto(layout: &LayoutGaleria, x: i32, y: i32, rolagem: i32, n: usize) -> Option<usize> {
    if y < layout.topo_grade || y >= layout.topo_grade + layout.altura_grade || x < layout.margem {
        return None;
    }
    let (gx, gy) = (x - layout.margem, y - layout.topo_grade + rolagem);
    let (col, lin) = (gx / (layout.cartao_l + layout.espaco), gy / (layout.cartao_a + layout.espaco));
    let dentro = gx % (layout.cartao_l + layout.espaco) < layout.cartao_l
        && gy % (layout.cartao_a + layout.espaco) < layout.cartao_a
        && col < layout.colunas;
    let i = (lin * layout.colunas + col) as usize;
    (dentro && i < n).then_some(i)
}

fn rolagem_maxima(layout: &LayoutGaleria, n: usize) -> i32 {
    let linhas = (n as i32 + layout.colunas - 1) / layout.colunas;
    (linhas * (layout.cartao_a + layout.espaco) - layout.espaco - layout.altura_grade).max(0)
}

fn mover_foco_grade(
    atual: Option<usize>,
    tecla: TeclaNav,
    total: usize,
    colunas: usize,
    linhas_visiveis: usize,
) -> Option<usize> {
    if total == 0 || colunas == 0 {
        return None;
    }
    let idx = atual.map(|i| i.min(total - 1)).unwrap_or(0);
    let pagina = (colunas * linhas_visiveis.max(1)).max(1);
    let novo = match tecla {
        TeclaNav::Esquerda => idx.saturating_sub(1),
        TeclaNav::Direita => (idx + 1).min(total - 1),
        TeclaNav::Cima => {
            if atual.is_none() {
                0
            } else {
                idx.saturating_sub(colunas)
            }
        }
        TeclaNav::Baixo => {
            if atual.is_none() {
                0
            } else {
                (idx + colunas).min(total - 1)
            }
        }
        TeclaNav::Inicio => 0,
        TeclaNav::Fim => total - 1,
        TeclaNav::PaginaAcima => idx.saturating_sub(pagina),
        TeclaNav::PaginaAbaixo => (idx + pagina).min(total - 1),
    };
    Some(novo)
}

fn garantir_foco_visivel(layout: &LayoutGaleria, ordem: usize, rolagem: i32, total: usize) -> i32 {
    let (_, y) = posicao(layout, ordem);
    let max = rolagem_maxima(layout, total);
    let mut novo = rolagem.clamp(0, max);
    if y < novo {
        novo = y;
    } else if y + layout.cartao_a > novo + layout.altura_grade {
        novo = y + layout.cartao_a - layout.altura_grade;
    }
    novo.clamp(0, max)
}

fn acumular_roda(acum: &mut i32, delta: i32, passo_roda: i32, rolagem: i32, max: i32) -> i32 {
    if max <= 0 {
        *acum = 0;
        return 0;
    }
    *acum += -delta * passo_roda;
    let pixels = *acum / WHEEL_DELTA as i32;
    *acum %= WHEEL_DELTA as i32;
    if pixels == 0 {
        return rolagem.clamp(0, max);
    }
    let novo = (rolagem + pixels).clamp(0, max);
    if novo == 0 || novo == max {
        *acum = 0;
    }
    novo
}

fn rects_intersectam(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn ordem_pendentes_miniaturas(e: &Estado) -> Vec<(usize, String)> {
    let mut visto = vec![false; e.itens.len()];
    let mut pendentes = Vec::new();
    let visiveis_max = (e.layout.colunas * e.layout.linhas_visiveis) as usize;
    let inicio_vis = ((e.rolagem / (e.layout.cartao_a + e.layout.espaco)).max(0) as usize) * e.layout.colunas as usize;
    for &idx in e.visiveis.iter().skip(inicio_vis).take(visiveis_max + e.layout.colunas as usize) {
        if idx < e.itens.len() && !visto[idx] && e.minis[idx].is_none() {
            visto[idx] = true;
            pendentes.push((idx, e.itens[idx].id.clone()));
        }
    }
    for (idx, item) in e.itens.iter().enumerate() {
        if !visto[idx] && e.minis[idx].is_none() {
            visto[idx] = true;
            pendentes.push((idx, item.id.clone()));
        }
    }
    pendentes
}

unsafe fn iniciar_carregamento_miniaturas(hwnd: HWND, e: &mut Estado) {
    e.worker_cancelar.store(true, Ordering::Release);
    e.worker_geracao = e.worker_geracao.wrapping_add(1);
    let pendentes = ordem_pendentes_miniaturas(e);
    if pendentes.is_empty() {
        return;
    }
    let cancelar = Arc::new(AtomicBool::new(false));
    let fila = Arc::new(Mutex::new(Vec::new()));
    e.worker_cancelar = Arc::clone(&cancelar);
    e.worker_fila = Arc::clone(&fila);

    let hwnd_raw = hwnd as usize;
    let geracao = e.worker_geracao;
    let pastas = e.pastas.clone();
    let cache_mini = e.cache_mini.clone();
    let mini_l = e.layout.mini_l;
    let mini_a = e.layout.mini_a;

    std::thread::spawn(move || {
        let mut lote = Vec::with_capacity(6);
        let mut tam_lote = 4usize;
        for (idx, id) in pendentes {
            if cancelar.load(Ordering::Acquire) {
                return;
            }
            if let Some(img) = catalogo::miniatura_nitida(&pastas, &cache_mini, &id, mini_l, mini_a) {
                lote.push((idx, img));
            }
            if lote.len() >= tam_lote {
                if cancelar.load(Ordering::Acquire) {
                    return;
                }
                if let Ok(mut f) = fila.lock() {
                    f.append(&mut lote);
                }
                if !cancelar.load(Ordering::Acquire) {
                    PostMessageW(hwnd_raw as HWND, WM_MINIATURAS_PRONTAS, geracao as WPARAM, 0);
                }
                tam_lote = 6;
            }
        }
        if !lote.is_empty() && !cancelar.load(Ordering::Acquire) {
            if let Ok(mut f) = fila.lock() {
                f.append(&mut lote);
            }
            if !cancelar.load(Ordering::Acquire) {
                PostMessageW(hwnd_raw as HWND, WM_MINIATURAS_PRONTAS, geracao as WPARAM, 0);
            }
        }
    });
}

/// Abre a galeria em DPI nativo do monitor sob o cursor e devolve o resultado.
pub fn escolher(
    pastas: &std::path::Path,
    cache_mini: &std::path::Path,
    cache_atlas: &std::path::Path,
    atual: &str,
    ativos: &[String],
    titulo: &str,
    minimizar_para_bandeja: bool,
) -> ResultadoGaleria {
    let dpi_inicial = sistema::dpi_do_monitor_do_cursor();
    let area = sistema::area_trabalho_do_cursor();
    let layout = LayoutGaleria::para_dpi(dpi_inicial, area.direita - area.esquerda, area.base - area.topo);

    let itens = catalogo::listar(pastas);
    let minis = vec![None; itens.len()];
    let escuro = tema::escuro_do_sistema();
    let Some(superficie) = (unsafe { SuperficieGaleria::criar(layout.largura, layout.altura) }) else {
        crate::log::registrar("failed to create entity gallery surface");
        return ResultadoGaleria::Fechado;
    };
    let Some(hwnd) = (unsafe { criar_janela(escuro, titulo, &layout, &area) }) else {
        return ResultadoGaleria::Fechado;
    };
    let fonte = unsafe { criar_fonte_px(layout.fonte_px, FW_NORMAL as i32) };
    let fonte_bold = unsafe { criar_fonte_px(layout.fonte_titulo_px, FW_SEMIBOLD as i32) };
    let busca = unsafe { criar_busca(hwnd, fonte, &layout) };
    let pincel_busca = unsafe { CreateSolidBrush(paleta(escuro).busca_fundo) };
    let visiveis: Vec<usize> = (0..itens.len()).collect();
    let focado = (!visiveis.is_empty()).then_some(0);

    let mut estado = Estado {
        layout,
        itens,
        minis,
        visiveis,
        categoria: Categoria::Todos,
        texto_busca: String::new(),
        zona: ZonaFoco::Busca,
        focado,
        slot_focado: 0,
        aba_sob_mouse: None,
        slot_sob_mouse: None,
        slot_fechar_sob_mouse: None,
        btn_limpar_busca_sob_mouse: false,
        btn_importar_sob_mouse: false,
        btn_limpar_filtros_sob_mouse: false,
        thumb_sob_mouse: false,
        arrastando_scroll: None,
        acum_roda: 0,
        rastreando_saida: false,
        atual: atual.to_string(),
        ativos: ativos.to_vec(),
        rolagem: 0,
        sob_mouse: None,
        acao: None,
        busca,
        busca_focada: true,
        fonte,
        fonte_bold,
        escuro,
        pincel_busca,
        pastas: pastas.to_path_buf(),
        cache_mini: cache_mini.to_path_buf(),
        cache_atlas: cache_atlas.to_path_buf(),
        minimizar_para_bandeja,
        minimizado_bandeja: false,
        superficie,
        previa: None,
        cache_previas: CachePrevias::novo(CAPACIDADE_CACHE_PREVIA),
        toast: None,
        worker_geracao: 0,
        worker_cancelar: Arc::new(AtomicBool::new(false)),
        worker_fila: Arc::new(Mutex::new(Vec::new())),
    };

    unsafe {
        iniciar_carregamento_miniaturas(hwnd, &mut estado);
        let estado_ptr = Box::into_raw(Box::new(RefCell::new(estado)));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, estado_ptr as isize);

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(busca);
        laco_modal(hwnd);

        if IsWindow(hwnd) != 0 {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        let estado = Box::from_raw(estado_ptr).into_inner();
        estado.worker_cancelar.store(true, Ordering::Release);
        DeleteObject(estado.fonte);
        DeleteObject(estado.fonte_bold);
        DeleteObject(estado.pincel_busca);
        if let Some(acao) = estado.acao {
            acao
        } else if estado.minimizado_bandeja {
            ResultadoGaleria::MinimizadoParaBandeja
        } else {
            ResultadoGaleria::Fechado
        }
    }
}

unsafe fn com_estado<R>(hwnd: HWND, f: impl FnOnce(&mut Estado) -> R) -> Option<R> {
    if hwnd.is_null() {
        return None;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Estado>;
    if ptr.is_null() {
        return None;
    }
    let Ok(mut guard) = (*ptr).try_borrow_mut() else {
        return None;
    };
    Some(f(&mut guard))
}

unsafe fn ctrl_pressionado() -> bool {
    GetKeyState(VK_CONTROL as i32) < 0
}

unsafe fn shift_pressionado() -> bool {
    GetKeyState(VK_SHIFT as i32) < 0
}

unsafe fn alt_pressionado() -> bool {
    GetKeyState(VK_MENU as i32) < 0
}

unsafe fn laco_modal(hwnd: HWND) {
    let mut msg: MSG = std::mem::zeroed();
    while IsWindow(hwnd) != 0 {
        let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
        if ret == 0 {
            PostQuitMessage(msg.wParam as i32); // devolve o WM_QUIT para o laço principal
            DestroyWindow(hwnd);
            return;
        }
        if ret < 0 {
            DestroyWindow(hwnd);
            return;
        }
        if tratar_tecla_modal(hwnd, &msg) {
            continue;
        }
        if msg.message == WM_MOUSEWHEEL {
            msg.hwnd = hwnd; // a roda vale para a grade mesmo com o foco na busca
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe fn tratar_tecla_modal(hwnd: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return false;
    }
    let vk = msg.wParam as u16;
    let ctrl = ctrl_pressionado();
    let alt = alt_pressionado();
    let shift = shift_pressionado();

    if vk == VK_ESCAPE {
        fechar(hwnd);
        return true;
    }
    if ctrl && !alt && vk == b'F' as u16 {
        focar_busca(hwnd);
        return true;
    }
    if alt && !ctrl {
        let idx = match vk {
            0x31..=0x37 => Some((vk - 0x31) as usize),
            0x61..=0x67 => Some((vk - 0x61) as usize),
            _ => None,
        };
        if let Some(i) = idx {
            if let Some(&cat) = Categoria::TODOS.get(i) {
                selecionar_categoria(hwnd, cat);
                return true;
            }
        }
    }
    if msg.message == WM_SYSKEYDOWN {
        return false;
    }
    if vk == VK_TAB && !ctrl && !alt {
        ciclar_zona(hwnd, shift);
        return true;
    }
    let zona = com_estado(hwnd, |e| e.zona).unwrap_or(ZonaFoco::Busca);
    match zona {
        ZonaFoco::Busca => match vk {
            VK_RETURN => {
                let ordem = com_estado(hwnd, |e| e.focado.unwrap_or(0)).unwrap_or(0);
                escolher_ordem(hwnd, ordem);
                true
            }
            VK_DOWN | VK_NEXT => {
                entrar_na_grade(hwnd);
                true
            }
            _ => false,
        },
        ZonaFoco::Abas => match vk {
            VK_LEFT => {
                mover_aba_teclado(hwnd, -1);
                true
            }
            VK_RIGHT => {
                mover_aba_teclado(hwnd, 1);
                true
            }
            VK_HOME => {
                selecionar_categoria(hwnd, Categoria::TODOS[0]);
                true
            }
            VK_END => {
                selecionar_categoria(hwnd, *Categoria::TODOS.last().unwrap());
                true
            }
            VK_DOWN | VK_RETURN | VK_SPACE => {
                entrar_na_grade(hwnd);
                true
            }
            _ => false,
        },
        ZonaFoco::Grade => match vk {
            VK_LEFT => {
                navegar_grade(hwnd, TeclaNav::Esquerda);
                true
            }
            VK_RIGHT => {
                navegar_grade(hwnd, TeclaNav::Direita);
                true
            }
            VK_UP => {
                navegar_grade(hwnd, TeclaNav::Cima);
                true
            }
            VK_DOWN => {
                navegar_grade(hwnd, TeclaNav::Baixo);
                true
            }
            VK_HOME => {
                navegar_grade(hwnd, TeclaNav::Inicio);
                true
            }
            VK_END => {
                navegar_grade(hwnd, TeclaNav::Fim);
                true
            }
            VK_PRIOR => {
                navegar_grade(hwnd, TeclaNav::PaginaAcima);
                true
            }
            VK_NEXT => {
                navegar_grade(hwnd, TeclaNav::PaginaAbaixo);
                true
            }
            VK_RETURN | VK_SPACE => {
                if let Some(Some(ordem)) = com_estado(hwnd, |e| e.focado) {
                    escolher_ordem(hwnd, ordem);
                }
                true
            }
            _ => false,
        },
        ZonaFoco::Party => match vk {
            VK_LEFT => {
                mover_slot_party_teclado(hwnd, -1);
                true
            }
            VK_RIGHT => {
                mover_slot_party_teclado(hwnd, 1);
                true
            }
            VK_HOME => {
                com_estado(hwnd, |e| e.slot_focado = 0);
                InvalidateRect(hwnd, null(), 0);
                true
            }
            VK_END => {
                com_estado(hwnd, |e| e.slot_focado = MAX_PETS - 1);
                InvalidateRect(hwnd, null(), 0);
                true
            }
            VK_RETURN | VK_SPACE => {
                ativar_slot_party_focado(hwnd);
                true
            }
            VK_DELETE | VK_BACK => {
                remover_slot_party_focado(hwnd);
                true
            }
            _ => false,
        },
    }
}

unsafe fn focar_busca(hwnd: HWND) {
    let busca = com_estado(hwnd, |e| {
        e.zona = ZonaFoco::Busca;
        e.busca_focada = true;
        e.busca
    });
    if let Some(b) = busca {
        SetFocus(b);
        SendMessageW(b, EM_SETSEL, 0, -1isize);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn ciclar_zona(hwnd: HWND, reverso: bool) {
    let destino = com_estado(hwnd, |e| {
        e.zona = e.zona.proxima(reverso);
        if e.zona == ZonaFoco::Grade && e.focado.is_none() && !e.visiveis.is_empty() {
            e.focado = Some(0);
        }
        e.busca_focada = e.zona == ZonaFoco::Busca;
        (e.zona, e.busca)
    });
    if let Some((zona, busca)) = destino {
        if zona == ZonaFoco::Busca {
            SetFocus(busca);
            SendMessageW(busca, EM_SETSEL, 0, -1isize);
        } else {
            SetFocus(hwnd);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn entrar_na_grade(hwnd: HWND) {
    let tem = com_estado(hwnd, |e| {
        if e.visiveis.is_empty() {
            return false;
        }
        e.zona = ZonaFoco::Grade;
        e.busca_focada = false;
        if e.focado.is_none() {
            e.focado = Some(0);
        }
        if let Some(ord) = e.focado {
            e.rolagem = garantir_foco_visivel(&e.layout, ord, e.rolagem, e.visiveis.len());
        }
        true
    });
    if tem == Some(true) {
        SetFocus(hwnd);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn mover_aba_teclado(hwnd: HWND, delta: isize) {
    let nova = com_estado(hwnd, |e| {
        let atual = Categoria::TODOS.iter().position(|&c| c == e.categoria).unwrap_or(0) as isize;
        let len = Categoria::TODOS.len() as isize;
        let proximo = (atual + delta).rem_euclid(len) as usize;
        Categoria::TODOS[proximo]
    });
    if let Some(cat) = nova {
        selecionar_categoria(hwnd, cat);
    }
}

unsafe fn navegar_grade(hwnd: HWND, tecla: TeclaNav) {
    let mudou = com_estado(hwnd, |e| {
        let novo = mover_foco_grade(
            e.focado,
            tecla,
            e.visiveis.len(),
            e.layout.colunas.max(1) as usize,
            e.layout.linhas_visiveis.max(1) as usize,
        );
        e.focado = novo;
        if let Some(ord) = novo {
            e.rolagem = garantir_foco_visivel(&e.layout, ord, e.rolagem, e.visiveis.len());
        }
    });
    if mudou.is_some() {
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn mover_slot_party_teclado(hwnd: HWND, delta: isize) {
    let mudou = com_estado(hwnd, |e| {
        let novo = (e.slot_focado as isize + delta).rem_euclid(MAX_PETS as isize) as usize;
        e.slot_focado = novo;
    });
    if mudou.is_some() {
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn ativar_slot_party_focado(hwnd: HWND) {
    enum AcaoSlot {
        Focar(String),
        Adicionar,
    }
    let acao = com_estado(hwnd, |e| {
        if let Some(id) = e.ativos.get(e.slot_focado) {
            AcaoSlot::Focar(id.clone())
        } else {
            AcaoSlot::Adicionar
        }
    });
    match acao {
        Some(AcaoSlot::Focar(id)) => focar_pet_na_grade(hwnd, &id),
        Some(AcaoSlot::Adicionar) => {
            com_estado(hwnd, |e| e.acao = Some(ResultadoGaleria::AdicionarNaParty));
            fechar(hwnd);
        }
        None => {}
    }
}

unsafe fn remover_slot_party_focado(hwnd: HWND) {
    let pode = com_estado(hwnd, |e| {
        if e.ativos.len() > 1 && e.slot_focado < e.ativos.len() {
            e.acao = Some(ResultadoGaleria::RemoverDaParty(e.slot_focado));
            true
        } else {
            false
        }
    });
    if pode == Some(true) {
        fechar(hwnd);
    }
}

fn fechar(hwnd: HWND) {
    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
}

fn escolher_ordem(hwnd: HWND, ordem: usize) {
    let achou = unsafe {
        com_estado(hwnd, |e| {
            let idx = *e.visiveis.get(ordem)?;
            e.acao = Some(ResultadoGaleria::Escolhido(e.itens[idx].id.clone()));
            Some(())
        })
        .flatten()
    };
    if achou.is_some() {
        fechar(hwnd);
    }
}

unsafe fn criar_janela(escuro: bool, titulo: &str, layout: &LayoutGaleria, area: &Area) -> Option<HWND> {
    let inst = GetModuleHandleW(null());
    let classe = w("DesktopPetsGaleria");
    CLASSE_GALERIA.call_once(|| {
        let (cx_big, cy_big) = (GetSystemMetricsForDpi(SM_CXICON, layout.dpi), GetSystemMetricsForDpi(SM_CYICON, layout.dpi));
        let (cx_sm, cy_sm) = (GetSystemMetricsForDpi(SM_CXSMICON, layout.dpi), GetSystemMetricsForDpi(SM_CYSMICON, layout.dpi));
        let h_icon = LoadImageW(inst, 1 as *const u16, IMAGE_ICON, cx_big, cy_big, LR_DEFAULTCOLOR) as HICON;
        let h_icon_sm = LoadImageW(inst, 1 as *const u16, IMAGE_ICON, cx_sm, cy_sm, LR_DEFAULTCOLOR) as HICON;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            lpszClassName: classe.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: if h_icon.is_null() { LoadIconW(inst, 1 as *const u16) } else { h_icon },
            hIconSm: h_icon_sm,
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
    });
    let estilo = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut r = RECT { left: 0, top: 0, right: layout.largura, bottom: layout.altura };
    AdjustWindowRectExForDpi(&mut r, estilo, 0, WS_EX_TOPMOST, layout.dpi);
    let (l, a) = (r.right - r.left, r.bottom - r.top);
    let x = (area.esquerda + (area.direita - area.esquerda - l) / 2)
        .clamp(area.esquerda, (area.direita - l).max(area.esquerda));
    let y = (area.topo + (area.base - area.topo - a) / 2)
        .clamp(area.topo, (area.base - a).max(area.topo));
    let titulo = w(titulo);
    let hwnd = CreateWindowExW(WS_EX_TOPMOST, classe.as_ptr(), titulo.as_ptr(), estilo, x, y, l, a, null_mut(), null_mut(), inst, null());
    if hwnd.is_null() {
        crate::log::registrar("failed to open entity gallery");
        return None;
    }
    let escuro_i32 = escuro as i32;
    DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &escuro_i32 as *const i32 as *const c_void, 4);
    let canto = DWMWCP_ROUND;
    DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &canto as *const i32 as *const c_void, 4);
    DragAcceptFiles(hwnd, 1);
    Some(hwnd)
}

unsafe fn criar_fonte_px(px: i32, peso: i32) -> HFONT {
    let nome = w("Segoe UI");
    CreateFontW(-px.max(8), 0, 0, 0, peso, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, nome.as_ptr())
}

unsafe fn criar_busca(pai: HWND, fonte: HFONT, layout: &LayoutGaleria) -> HWND {
    let classe = w("EDIT");
    let estilo = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32;
    let (bx, by, bl, ba) = retangulo_edit_busca(layout);
    let busca = CreateWindowExW(
        0,
        classe.as_ptr(),
        null(),
        estilo,
        bx,
        by,
        bl,
        ba,
        pai,
        ID_BUSCA as HMENU,
        GetModuleHandleW(null()),
        null(),
    );
    SendMessageW(busca, WM_SETFONT, fonte as WPARAM, 1);
    let dica = w("Search entity by name or category…");
    SendMessageW(busca, EM_SETCUEBANNER, 1, dica.as_ptr() as LPARAM);
    busca
}

unsafe fn utf16_ptr_eq_ignore_ascii_case(ptr: *const u16, alvo: &str) -> bool {
    if ptr.is_null() {
        return false;
    }
    for (i, &b) in alvo.as_bytes().iter().enumerate() {
        let u = *ptr.add(i);
        if u == 0 || u > 127 || !(u as u8).eq_ignore_ascii_case(&b) {
            return false;
        }
    }
    *ptr.add(alvo.len()) == 0
}

unsafe fn atualizar_tema(hwnd: HWND) {
    let novo_escuro = tema::escuro_do_sistema();
    let dados = com_estado(hwnd, |e| {
        if e.escuro == novo_escuro {
            return None;
        }
        e.escuro = novo_escuro;
        let antigo_pincel = e.pincel_busca;
        e.pincel_busca = CreateSolidBrush(paleta(novo_escuro).busca_fundo);
        Some((antigo_pincel, e.busca))
    })
    .flatten();
    if let Some((antigo_pincel, busca)) = dados {
        DeleteObject(antigo_pincel);
        let escuro_i32 = novo_escuro as i32;
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &escuro_i32 as *const i32 as *const c_void,
            4,
        );
        InvalidateRect(busca, null(), 1);
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn garantir_rastreamento_saida(hwnd: HWND) {
    let precisa = com_estado(hwnd, |e| {
        if e.rastreando_saida {
            false
        } else {
            e.rastreando_saida = true;
            true
        }
    });
    if precisa == Some(true) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        TrackMouseEvent(&mut tme);
    }
}

unsafe fn mostrar_toast(hwnd: HWND, texto: String, erro: bool) {
    let r = com_estado(hwnd, |e| {
        e.toast = Some(Toast { texto, erro });
        retangulo_toast(&e.layout)
    });
    if let Some(r) = r {
        SetTimer(hwnd, ID_TIMER_TOAST, DURACAO_TOAST_MS, None);
        InvalidateRect(hwnd, &r, 0);
    }
}

unsafe fn limpar_filtros(hwnd: HWND) {
    let busca = com_estado(hwnd, |e| e.busca);
    if let Some(b) = busca {
        SetWindowTextW(b, w("").as_ptr());
    }
    com_estado(hwnd, |e| {
        e.categoria = Categoria::Todos;
        e.texto_busca.clear();
        e.visiveis = catalogo::filtrar_categoria(&e.itens, Categoria::Todos, "");
        e.rolagem = 0;
        e.sob_mouse = None;
        e.previa = None;
        e.focado = (!e.visiveis.is_empty()).then_some(0);
    });
    KillTimer(hwnd, ID_TIMER_PREVIA);
    InvalidateRect(hwnd, null(), 0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_DPICHANGED => {
            if lp != 0 {
                let novo_dpi = (wp & 0xFFFF) as u32;
                let sugestao = *(lp as *const RECT);
                tratar_dpi_mudou(hwnd, novo_dpi, &sugestao);
            }
            0
        }
        WM_SETTINGCHANGE => {
            if lp == 0 || utf16_ptr_eq_ignore_ascii_case(lp as *const u16, "ImmersiveColorSet") {
                atualizar_tema(hwnd);
            }
            0
        }
        WM_MINIATURAS_PRONTAS => {
            let sujos = com_estado(hwnd, |e| {
                if wp as u64 != e.worker_geracao {
                    return Vec::new();
                }
                let mut lote = Vec::new();
                if let Ok(mut f) = e.worker_fila.lock() {
                    std::mem::swap(&mut lote, &mut *f);
                }
                let mut ret = Vec::new();
                for (idx, img) in lote {
                    if idx < e.minis.len() {
                        e.minis[idx] = Some(img);
                        if let Some(ordem) = e.visiveis.iter().position(|&v| v == idx) {
                            if let Some(r) = retangulo_cartao(&e.layout, ordem, e.rolagem) {
                                ret.push(r);
                            }
                        }
                    }
                }
                ret
            });
            if let Some(sujos) = sujos {
                for r in sujos {
                    InvalidateRect(hwnd, &r, 0);
                }
            }
            0
        }
        WM_COMMAND if (wp & 0xFFFF) == ID_BUSCA => {
            let notif = ((wp >> 16) & 0xFFFF) as u32;
            match notif {
                EN_CHANGE => {
                    refiltrar(hwnd);
                }
                EN_SETFOCUS | EN_KILLFOCUS => {
                    let r = com_estado(hwnd, |e| {
                        e.busca_focada = notif == EN_SETFOCUS;
                        if e.busca_focada {
                            e.zona = ZonaFoco::Busca;
                        }
                        retangulo_container_busca(&e.layout)
                    });
                    if let Some(r) = r {
                        InvalidateRect(hwnd, &r, 0);
                    }
                }
                _ => {}
            }
            0
        }
        WM_CTLCOLOREDIT => com_estado(hwnd, |e| {
            let p = paleta(e.escuro);
            SetTextColor(wp as HDC, p.busca_texto);
            SetBkColor(wp as HDC, p.busca_fundo);
            e.pincel_busca as isize
        })
        .unwrap_or(0),
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            let mudou = com_estado(hwnd, |e| {
                let passo_roda = (e.layout.cartao_a + e.layout.espaco) / 2;
                let max = rolagem_maxima(&e.layout, e.visiveis.len());
                let antes = e.rolagem;
                e.rolagem = acumular_roda(&mut e.acum_roda, delta, passo_roda, e.rolagem, max);
                e.rolagem != antes
            });
            if mudou == Some(true) {
                let mut pt = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 {
                    atualizar_previa_sob_mouse(hwnd, pt.x, pt.y);
                }
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let capturou = com_estado(hwnd, |e| {
                let Some((trilho, thumb, max)) = metricas_scroll(&e.layout, e.visiveis.len(), e.rolagem) else {
                    return (false, false);
                };
                if ponto_em_rect(thumb, x, y) {
                    e.arrastando_scroll = Some(y - thumb.top);
                    e.sob_mouse = None;
                    e.previa = None;
                    return (true, false);
                }
                if ponto_em_rect(trilho, x, y) {
                    let thumb_a = thumb.bottom - thumb.top;
                    let novo_top = y - thumb_a / 2;
                    e.rolagem = thumb_y_para_rolagem(&e.layout, novo_top, thumb_a, max);
                    e.arrastando_scroll = Some(thumb_a / 2);
                    e.sob_mouse = None;
                    e.previa = None;
                    return (true, true);
                }
                (false, false)
            });
            if let Some((true, rolou)) = capturou {
                KillTimer(hwnd, ID_TIMER_PREVIA);
                SetCapture(hwnd);
                if rolou {
                    atualizar_previa_sob_mouse(hwnd, x, y);
                }
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CAPTURECHANGED => {
            if com_estado(hwnd, |e| e.arrastando_scroll.take().is_some()) == Some(true) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSEMOVE => {
            garantir_rastreamento_saida(hwnd);
            let arrastou = com_estado(hwnd, |e| {
                let offset = e.arrastando_scroll?;
                let (_, thumb, max) = metricas_scroll(&e.layout, e.visiveis.len(), e.rolagem)?;
                let thumb_a = thumb.bottom - thumb.top;
                let antes = e.rolagem;
                e.rolagem = thumb_y_para_rolagem(&e.layout, y - offset, thumb_a, max);
                Some(e.rolagem != antes)
            })
            .flatten();
            if let Some(mudou_scroll) = arrastou {
                if mudou_scroll {
                    InvalidateRect(hwnd, null(), 0);
                }
                return 0;
            }

            let mut sujos: Vec<RECT> = Vec::new();
            com_estado(hwnd, |e| {
                let novo_slot = slot_party_no_ponto(&e.layout, x, y);
                let novo_fechar = if e.ativos.len() > 1 {
                    novo_slot.filter(|&s| s < e.ativos.len() && ponto_em_rect(retangulo_fechar_slot_party(&e.layout, s), x, y))
                } else {
                    None
                };
                if std::mem::replace(&mut e.slot_sob_mouse, novo_slot) != novo_slot
                    || std::mem::replace(&mut e.slot_fechar_sob_mouse, novo_fechar) != novo_fechar
                {
                    sujos.push(RECT {
                        left: 0,
                        top: e.layout.party_topo,
                        right: e.layout.largura,
                        bottom: e.layout.party_topo + e.layout.party_a,
                    });
                }

                let novo_limpar_busca = !e.texto_busca.is_empty() && ponto_em_rect(retangulo_limpar_busca(&e.layout), x, y);
                let novo_importar = ponto_em_rect(retangulo_btn_importar(&e.layout), x, y);
                if std::mem::replace(&mut e.btn_limpar_busca_sob_mouse, novo_limpar_busca) != novo_limpar_busca {
                    sujos.push(retangulo_limpar_busca(&e.layout));
                }
                if std::mem::replace(&mut e.btn_importar_sob_mouse, novo_importar) != novo_importar {
                    sujos.push(retangulo_btn_importar(&e.layout));
                }

                let nova_aba = aba_no_ponto(&e.layout, x, y);
                if std::mem::replace(&mut e.aba_sob_mouse, nova_aba) != nova_aba {
                    sujos.push(RECT {
                        left: 0,
                        top: e.layout.abas_topo,
                        right: e.layout.largura,
                        bottom: e.layout.abas_topo + e.layout.abas_a,
                    });
                }

                let novo_limpar_filtros = e.visiveis.is_empty()
                    && !e.itens.is_empty()
                    && ponto_em_rect(retangulo_limpar_filtros(&e.layout), x, y);
                if std::mem::replace(&mut e.btn_limpar_filtros_sob_mouse, novo_limpar_filtros) != novo_limpar_filtros {
                    sujos.push(retangulo_limpar_filtros(&e.layout));
                }

                let novo_thumb = metricas_scroll(&e.layout, e.visiveis.len(), e.rolagem)
                    .is_some_and(|(trilho, _, _)| ponto_em_rect(trilho, x, y));
                if std::mem::replace(&mut e.thumb_sob_mouse, novo_thumb) != novo_thumb {
                    sujos.push(retangulo_trilho_scroll(&e.layout));
                }
            });
            for r in sujos {
                InvalidateRect(hwnd, &r, 0);
            }
            atualizar_previa_sob_mouse(hwnd, x, y);
            0
        }
        WM_MOUSELEAVE => {
            let houve = com_estado(hwnd, |e| {
                e.rastreando_saida = false;
                let mudou = e.sob_mouse.is_some()
                    || e.aba_sob_mouse.is_some()
                    || e.slot_sob_mouse.is_some()
                    || e.slot_fechar_sob_mouse.is_some()
                    || e.btn_limpar_busca_sob_mouse
                    || e.btn_importar_sob_mouse
                    || e.btn_limpar_filtros_sob_mouse
                    || e.thumb_sob_mouse
                    || e.previa.is_some();
                e.sob_mouse = None;
                e.aba_sob_mouse = None;
                e.slot_sob_mouse = None;
                e.slot_fechar_sob_mouse = None;
                e.btn_limpar_busca_sob_mouse = false;
                e.btn_importar_sob_mouse = false;
                e.btn_limpar_filtros_sob_mouse = false;
                e.thumb_sob_mouse = false;
                e.previa = None;
                mudou
            });
            KillTimer(hwnd, ID_TIMER_PREVIA);
            if houve == Some(true) {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_DROPFILES => {
            importar_solto(hwnd, wp as HDROP);
            0
        }
        WM_SYSCOMMAND if (wp & 0xFFF0) == SC_MINIMIZE as usize => {
            let para_bandeja = com_estado(hwnd, |e| {
                if e.minimizar_para_bandeja {
                    e.minimizado_bandeja = true;
                    true
                } else {
                    false
                }
            });
            if para_bandeja == Some(true) {
                fechar(hwnd);
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_TIMER if wp == ID_TIMER_PREVIA => {
            if let Some(Some(r)) =
                com_estado(hwnd, |e| e.sob_mouse.and_then(|ordem| retangulo_cartao(&e.layout, ordem, e.rolagem)))
            {
                InvalidateRect(hwnd, &r, 0);
            }
            0
        }
        WM_TIMER if wp == ID_TIMER_TOAST => {
            KillTimer(hwnd, ID_TIMER_TOAST);
            if let Some(r) = com_estado(hwnd, |e| {
                e.toast = None;
                retangulo_toast(&e.layout)
            }) {
                InvalidateRect(hwnd, &r, 0);
            }
            0
        }
        WM_LBUTTONUP => {
            if com_estado(hwnd, |e| e.arrastando_scroll.take().is_some()) == Some(true) {
                ReleaseCapture();
                InvalidateRect(hwnd, null(), 0);
                return 0;
            }
            enum Clique {
                FecharToast(RECT),
                LimparBusca,
                Importar,
                FocarBusca,
                Party(AcaoParty, Option<String>),
                Categoria(Categoria),
                LimparFiltros,
                Cartao(usize),
            }
            let clique = com_estado(hwnd, |e| {
                if e.toast.is_some() && ponto_em_rect(retangulo_toast(&e.layout), x, y) {
                    e.toast = None;
                    return Some(Clique::FecharToast(retangulo_toast(&e.layout)));
                }
                if !e.texto_busca.is_empty() && ponto_em_rect(retangulo_limpar_busca(&e.layout), x, y) {
                    return Some(Clique::LimparBusca);
                }
                if ponto_em_rect(retangulo_btn_importar(&e.layout), x, y) {
                    return Some(Clique::Importar);
                }
                if ponto_em_rect(retangulo_container_busca(&e.layout), x, y) {
                    return Some(Clique::FocarBusca);
                }
                if let Some(acao) = hit_test_party(&e.layout, e.ativos.len(), x, y) {
                    let pet_id = match acao {
                        AcaoParty::Focar(slot) => e.ativos.get(slot).cloned(),
                        _ => None,
                    };
                    return Some(Clique::Party(acao, pet_id));
                }
                if let Some(cat) = aba_no_ponto(&e.layout, x, y) {
                    return Some(Clique::Categoria(cat));
                }
                if e.visiveis.is_empty() && !e.itens.is_empty() && ponto_em_rect(retangulo_limpar_filtros(&e.layout), x, y) {
                    return Some(Clique::LimparFiltros);
                }
                if let Some(ordem) = cartao_no_ponto(&e.layout, x, y, e.rolagem, e.visiveis.len()) {
                    return Some(Clique::Cartao(ordem));
                }
                None
            })
            .flatten();

            match clique {
                Some(Clique::FecharToast(r)) => {
                    KillTimer(hwnd, ID_TIMER_TOAST);
                    InvalidateRect(hwnd, &r, 0);
                }
                Some(Clique::LimparBusca) => {
                    let busca = com_estado(hwnd, |e| e.busca);
                    if let Some(b) = busca {
                        SetWindowTextW(b, w("").as_ptr());
                        SetFocus(b);
                    }
                }
                Some(Clique::Importar) => {
                    importar_pelo_dialogo(hwnd);
                }
                Some(Clique::FocarBusca) => {
                    focar_busca(hwnd);
                }
                Some(Clique::Party(AcaoParty::Remover(slot), _)) => {
                    com_estado(hwnd, |e| e.acao = Some(ResultadoGaleria::RemoverDaParty(slot)));
                    fechar(hwnd);
                }
                Some(Clique::Party(AcaoParty::Adicionar, _)) => {
                    com_estado(hwnd, |e| e.acao = Some(ResultadoGaleria::AdicionarNaParty));
                    fechar(hwnd);
                }
                Some(Clique::Party(AcaoParty::Focar(_), Some(pet_id))) => {
                    SetFocus(hwnd);
                    focar_pet_na_grade(hwnd, &pet_id);
                }
                Some(Clique::Party(AcaoParty::Focar(_), None)) => {}
                Some(Clique::Categoria(cat)) => {
                    SetFocus(hwnd);
                    selecionar_categoria(hwnd, cat);
                }
                Some(Clique::LimparFiltros) => {
                    limpar_filtros(hwnd);
                    focar_busca(hwnd);
                }
                Some(Clique::Cartao(ordem)) => {
                    escolher_ordem(hwnd, ordem);
                }
                None => {}
            }
            0
        }
        WM_SETCURSOR
            if (lp & 0xFFFF) as u32 == HTCLIENT
                && com_estado(hwnd, |e| {
                    e.sob_mouse.is_some()
                        || e.aba_sob_mouse.is_some()
                        || e.slot_sob_mouse.is_some()
                        || e.btn_limpar_busca_sob_mouse
                        || e.btn_importar_sob_mouse
                        || e.btn_limpar_filtros_sob_mouse
                        || e.thumb_sob_mouse
                        || e.arrastando_scroll.is_some()
                }) == Some(true) =>
        {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            1
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            pintar(hwnd);
            0
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn tratar_dpi_mudou(hwnd: HWND, novo_dpi: u32, sugestao: &RECT) {
    let Some((dpi_atual, busca)) = com_estado(hwnd, |e| (e.layout.dpi, e.busca)) else {
        return;
    };
    let novo_dpi = novo_dpi.clamp(96, 384);
    if novo_dpi == dpi_atual {
        return;
    }
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let (max_w, max_h) = if !mon.is_null() && GetMonitorInfoW(mon, &mut mi) != 0 {
        (mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top)
    } else {
        let a = sistema::area_trabalho();
        (a.direita - a.esquerda, a.base - a.topo)
    };
    let novo_layout = LayoutGaleria::para_dpi(novo_dpi, max_w, max_h);
    let Some(nova_superficie) = SuperficieGaleria::criar(novo_layout.largura, novo_layout.altura) else {
        return;
    };
    let nova_fonte = criar_fonte_px(novo_layout.fonte_px, FW_NORMAL as i32);
    let nova_fonte_bold = criar_fonte_px(novo_layout.fonte_titulo_px, FW_SEMIBOLD as i32);

    let (antiga_fonte, antiga_bold) = match com_estado(hwnd, |e| {
        let antiga = e.fonte;
        let antiga_b = e.fonte_bold;
        e.layout = novo_layout;
        e.superficie = nova_superficie;
        e.fonte = nova_fonte;
        e.fonte_bold = nova_fonte_bold;
        e.minis = vec![None; e.itens.len()];
        e.previa = None;
        e.cache_previas.limpar();
        e.rolagem = e.rolagem.clamp(0, rolagem_maxima(&e.layout, e.visiveis.len()));
        iniciar_carregamento_miniaturas(hwnd, e);
        (antiga, antiga_b)
    }) {
        Some(f) => f,
        None => {
            DeleteObject(nova_fonte);
            DeleteObject(nova_fonte_bold);
            return;
        }
    };
    KillTimer(hwnd, ID_TIMER_PREVIA);
    let (bx, by, bl, ba) = retangulo_edit_busca(&novo_layout);
    MoveWindow(busca, bx, by, bl, ba, 1);
    SendMessageW(busca, WM_SETFONT, nova_fonte as WPARAM, 1);
    DeleteObject(antiga_fonte);
    DeleteObject(antiga_bold);

    let estilo = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let mut r = RECT { left: 0, top: 0, right: novo_layout.largura, bottom: novo_layout.altura };
    AdjustWindowRectExForDpi(&mut r, estilo, 0, ex, novo_layout.dpi);
    SetWindowPos(
        hwnd,
        null_mut(),
        sugestao.left,
        sugestao.top,
        r.right - r.left,
        r.bottom - r.top,
        SWP_NOZORDER | SWP_NOACTIVATE,
    );
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn refiltrar(hwnd: HWND) {
    let Some(busca) = com_estado(hwnd, |e| e.busca) else { return };
    let mut buf = [0u16; 128];
    let n = GetWindowTextW(busca, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let texto = String::from_utf16_lossy(&buf[..n]);
    com_estado(hwnd, |e| {
        e.texto_busca = texto;
        e.visiveis = catalogo::filtrar_categoria(&e.itens, e.categoria, &e.texto_busca);
        e.rolagem = 0;
        e.sob_mouse = None;
        e.previa = None;
        e.focado = (!e.visiveis.is_empty()).then_some(0);
    });
    KillTimer(hwnd, ID_TIMER_PREVIA);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn selecionar_categoria(hwnd: HWND, cat: Categoria) {
    com_estado(hwnd, |e| {
        e.categoria = cat;
        e.visiveis = catalogo::filtrar_categoria(&e.itens, e.categoria, &e.texto_busca);
        e.rolagem = 0;
        e.sob_mouse = None;
        e.previa = None;
        e.focado = (!e.visiveis.is_empty()).then_some(0);
    });
    KillTimer(hwnd, ID_TIMER_PREVIA);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn focar_pet_na_grade(hwnd: HWND, pet_id: &str) {
    let busca = com_estado(hwnd, |e| e.busca);
    if let Some(b) = busca {
        SetWindowTextW(b, w("").as_ptr());
    }
    com_estado(hwnd, |e| {
        e.categoria = Categoria::Todos;
        e.texto_busca.clear();
        e.visiveis = catalogo::filtrar_categoria(&e.itens, Categoria::Todos, "");
        if let Some(ordem) = e.visiveis.iter().position(|&idx| e.itens[idx].id == pet_id) {
            let lin = ordem as i32 / e.layout.colunas;
            let max = rolagem_maxima(&e.layout, e.visiveis.len());
            let destino = (lin * (e.layout.cartao_a + e.layout.espaco)).clamp(0, max);
            e.rolagem = destino;
            e.sob_mouse = Some(ordem);
            e.focado = Some(ordem);
            e.zona = ZonaFoco::Grade;
        }
        e.previa = None;
    });
    KillTimer(hwnd, ID_TIMER_PREVIA);
    InvalidateRect(hwnd, null(), 0);
}

unsafe fn importar_solto(hwnd: HWND, hdrop: HDROP) {
    let len = DragQueryFileW(hdrop, 0, null_mut(), 0);
    let origem = if len > 0 {
        let mut buf = vec![0u16; len as usize + 1];
        let n = DragQueryFileW(hdrop, 0, buf.as_mut_ptr(), buf.len() as u32) as usize;
        Some(PathBuf::from(OsString::from_wide(&buf[..n])))
    } else {
        None
    };
    DragFinish(hdrop);
    let Some(origem) = origem else { return };
    importar_caminho_e_recarregar(hwnd, &origem);
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: HWND,
    h_instance: HINSTANCE,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *const c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

unsafe fn escolher_arquivo_zip_dialogo(hwnd: HWND) -> Option<PathBuf> {
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;

    let mod_name = w("comdlg32.dll");
    let hmod = LoadLibraryW(mod_name.as_ptr());
    if hmod.is_null() {
        return None;
    }
    let proc = GetProcAddress(hmod, b"GetOpenFileNameW\0".as_ptr());
    let Some(proc_fn) = proc else {
        FreeLibrary(hmod);
        return None;
    };
    let get_open_file_name: unsafe extern "system" fn(*mut OpenFileNameW) -> i32 = std::mem::transmute(proc_fn);

    let mut arquivo = vec![0u16; 4096];
    let filtro: Vec<u16> = "Overlay Packages (*.zip)\0*.zip\0All files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let titulo = w("Import overlay package (.zip)");
    let mut ofn: OpenFileNameW = std::mem::zeroed();
    ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
    ofn.hwnd_owner = hwnd;
    ofn.lpstr_filter = filtro.as_ptr();
    ofn.n_filter_index = 1;
    ofn.lpstr_file = arquivo.as_mut_ptr();
    ofn.n_max_file = arquivo.len() as u32;
    ofn.lpstr_title = titulo.as_ptr();
    ofn.flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST;

    let ok = get_open_file_name(&mut ofn);
    FreeLibrary(hmod);
    if ok == 0 {
        return None;
    }
    let len = arquivo.iter().position(|&c| c == 0).unwrap_or(0);
    (len > 0).then(|| PathBuf::from(OsString::from_wide(&arquivo[..len])))
}

unsafe fn importar_pelo_dialogo(hwnd: HWND) {
    if let Some(caminho) = escolher_arquivo_zip_dialogo(hwnd) {
        importar_caminho_e_recarregar(hwnd, &caminho);
    }
}

unsafe fn importar_caminho_e_recarregar(hwnd: HWND, origem: &Path) {
    let Some(pastas) = com_estado(hwnd, |e| e.pastas.clone()) else {
        return;
    };
    let espera = SetCursor(LoadCursorW(null_mut(), IDC_WAIT));
    let resultado = importar::importar_caminho(origem, &pastas);
    SetCursor(espera);
    match resultado {
        Ok(novo_id) => {
            let novos_itens = catalogo::listar(&pastas);
            com_estado(hwnd, |e| {
                let mut mapa: HashMap<String, Option<RgbaImage>> = e
                    .itens
                    .drain(..)
                    .zip(e.minis.drain(..))
                    .map(|(it, m)| (it.id, m))
                    .collect();
                mapa.remove(&novo_id);
                e.minis = novos_itens.iter().map(|it| mapa.remove(&it.id).flatten()).collect();
                e.itens = novos_itens;
                e.cache_previas.remover(&novo_id);
                e.categoria = Categoria::Todos;
                e.visiveis = catalogo::filtrar_categoria(&e.itens, e.categoria, &e.texto_busca);
                e.sob_mouse = None;
                e.previa = None;
                if let Some(ord) = e.visiveis.iter().position(|&idx| e.itens[idx].id == novo_id) {
                    e.focado = Some(ord);
                    e.rolagem = garantir_foco_visivel(&e.layout, ord, 0, e.visiveis.len());
                } else {
                    e.rolagem = 0;
                    e.focado = (!e.visiveis.is_empty()).then_some(0);
                }
                iniciar_carregamento_miniaturas(hwnd, e);
            });
            KillTimer(hwnd, ID_TIMER_PREVIA);
            mostrar_toast(hwnd, format!("Importado: {novo_id} — clique para usar"), false);
            InvalidateRect(hwnd, null(), 0);
        }
        Err(erro) => {
            crate::log::registrar(&format!("erro ao importar pacote: {erro}"));
            mostrar_toast(hwnd, format!("Erro ao importar: {erro}"), true);
        }
    }
}

/// Atualiza qual cartão está sob o mouse e, quando muda, troca a prévia animada (carrega sob demanda ou cache LRU)
/// e liga/desliga o timer que a mantém rodando.
unsafe fn atualizar_previa_sob_mouse(hwnd: HWND, x: i32, y: i32) {
    enum AcaoPrevia {
        HitCache(usize, Arc<QuadrosPrevia>),
        Carregar(usize, PathBuf, PathBuf, Item, f32),
        Limpar,
    }
    let acao = com_estado(hwnd, |e| {
        let novo = cartao_no_ponto(&e.layout, x, y, e.rolagem, e.visiveis.len());
        let antigo = std::mem::replace(&mut e.sob_mouse, novo);
        if antigo == novo {
            return None;
        }
        let Some(ordem) = novo else {
            e.previa = None;
            return Some((antigo, novo, AcaoPrevia::Limpar));
        };
        let Some(&idx_item) = e.visiveis.get(ordem) else {
            e.previa = None;
            return Some((antigo, novo, AcaoPrevia::Limpar));
        };
        let id = e.itens[idx_item].id.clone();
        if let Some(dados) = e.cache_previas.obter(&id) {
            return Some((antigo, novo, AcaoPrevia::HitCache(idx_item, dados)));
        }
        Some((
            antigo,
            novo,
            AcaoPrevia::Carregar(
                idx_item,
                e.pastas.clone(),
                e.cache_atlas.clone(),
                e.itens[idx_item].clone(),
                e.layout.escala_previa(),
            ),
        ))
    })
    .flatten();

    let Some((antigo, novo, acao)) = acao else {
        return;
    };
    match acao {
        AcaoPrevia::HitCache(idx, dados) => {
            com_estado(hwnd, |e| {
                e.previa = Some(Previa { indice_item: idx, t0: Instant::now(), dados });
            });
            SetTimer(hwnd, ID_TIMER_PREVIA, INTERVALO_PREVIA_MS, None);
        }
        AcaoPrevia::Carregar(idx, pastas, cache_atlas, item, escala_previa) => {
            if let Some(dados) = carregar_quadros_previa(&pastas, &cache_atlas, &item, escala_previa) {
                com_estado(hwnd, |e| {
                    if e.sob_mouse == novo {
                        e.cache_previas.inserir(item.id.clone(), Arc::clone(&dados));
                        e.previa = Some(Previa { indice_item: idx, t0: Instant::now(), dados });
                    }
                });
                SetTimer(hwnd, ID_TIMER_PREVIA, INTERVALO_PREVIA_MS, None);
            } else {
                com_estado(hwnd, |e| e.previa = None);
                KillTimer(hwnd, ID_TIMER_PREVIA);
            }
        }
        AcaoPrevia::Limpar => {
            KillTimer(hwnd, ID_TIMER_PREVIA);
        }
    }
    let sujos = com_estado(hwnd, |e| {
        let mut r = Vec::new();
        if let Some(ord) = antigo.and_then(|o| retangulo_cartao(&e.layout, o, e.rolagem)) {
            r.push(ord);
        }
        if let Some(ord) = novo.and_then(|o| retangulo_cartao(&e.layout, o, e.rolagem)) {
            r.push(ord);
        }
        r
    });
    if let Some(sujos) = sujos {
        for r in sujos {
            InvalidateRect(hwnd, &r, 0);
        }
    }
}

/// Reutiliza o DIB persistente da galeria (fundo, cartões, miniaturas), escreve os nomes com GDI e copia a área suja.
unsafe fn pintar(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc_janela = BeginPaint(hwnd, &mut ps);
    let rc_paint = ps.rcPaint;
    com_estado(hwnd, |e| {
        let dc = e.superficie.dc;
        let (largura, altura) = (e.superficie.largura, e.superficie.altura);
        let sujo = RECT {
            left: rc_paint.left.max(0),
            top: rc_paint.top.max(0),
            right: rc_paint.right.min(largura),
            bottom: rc_paint.bottom.min(altura),
        };
        if sujo.left >= sujo.right || sujo.top >= sujo.bottom {
            return;
        }
        let px = std::slice::from_raw_parts_mut(e.superficie.bits, (largura * altura * 4) as usize);
        GdiFlush();
        desenhar_cartoes(px, e, sujo);
        GdiFlush();
        escrever_nomes(dc, e, sujo);
        let (w, h) = (sujo.right - sujo.left, sujo.bottom - sujo.top);
        BitBlt(dc_janela, sujo.left, sujo.top, w, h, dc, sujo.left, sujo.top, SRCCOPY);
    });
    EndPaint(hwnd, &ps);
}

/// Retângulo do cartão na área cliente, cortado à faixa visível da grade (`None` = fora da vista).
fn retangulo(layout: &LayoutGaleria, ordem: usize, rolagem: i32) -> Option<(i32, i32, i32, i32)> {
    let (x, y) = posicao(layout, ordem);
    let y = layout.topo_grade + y - rolagem;
    let (topo, base) = (y.max(layout.topo_grade), (y + layout.cartao_a).min(layout.topo_grade + layout.altura_grade));
    (topo < base).then_some((x, y, topo, base))
}

/// `RECT` do cartão (incluindo `borda_atual`), recortado à área visível da grade, para invalidação pontual no timer.
fn retangulo_cartao(layout: &LayoutGaleria, ordem: usize, rolagem: i32) -> Option<RECT> {
    let (x, y) = posicao(layout, ordem);
    let y = layout.topo_grade + y - rolagem;
    let left = (x - layout.borda_atual).max(0);
    let right = (x + layout.cartao_l + layout.borda_atual).min(layout.largura);
    let top = (y - layout.borda_atual).max(layout.topo_grade);
    let bottom = (y + layout.cartao_a + layout.borda_atual).min(layout.topo_grade + layout.altura_grade);
    (left < right && top < bottom).then_some(RECT { left, top, right, bottom })
}

fn recuo_canto(dy: i32, r: i32) -> i32 {
    if r <= 0 || dy >= r {
        return 0;
    }
    let cy = r as f32 - 0.5 - dy as f32;
    let rf = r as f32;
    let dx = rf - (rf * rf - cy * cy).max(0.0).sqrt();
    dx.floor().max(0.0) as i32
}

/// Retângulo de cor sólida com recorte completo em `clip`, usando preenchimento `u32` BGRA alinhado.
fn preencher_clip(px: &mut [u8], largura: i32, x: i32, y: i32, l: i32, a: i32, cor: [u8; 3], clip: RECT) {
    let x0 = x.max(clip.left).max(0);
    let x1 = (x + l).min(clip.right).min(largura);
    let y0 = y.max(clip.top).max(0);
    let y1 = (y + a).min(clip.bottom);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let pixel_bytes = [cor[0], cor[1], cor[2], 0xFF];
    let pixel = u32::from_le_bytes(pixel_bytes);
    let (pref, words, suff) = unsafe { px.align_to_mut::<u32>() };
    if pref.is_empty() && suff.is_empty() {
        let stride = largura as usize;
        for yy in y0..y1 {
            let base = yy as usize * stride;
            words[base + x0 as usize..base + x1 as usize].fill(pixel);
        }
    } else {
        let stride = largura as usize * 4;
        for yy in y0..y1 {
            let row = &mut px[yy as usize * stride..];
            for xx in x0..x1 {
                let o = xx as usize * 4;
                row[o..o + 4].copy_from_slice(&pixel_bytes);
            }
        }
    }
}

fn preencher_arredondado(
    px: &mut [u8],
    largura: i32,
    x: i32,
    y: i32,
    l: i32,
    a: i32,
    raio: i32,
    cor: [u8; 3],
    clip: RECT,
    topo_apenas: bool,
) {
    let r = raio.min(l / 2).min(a / 2).max(0);
    if r == 0 {
        preencher_clip(px, largura, x, y, l, a, cor, clip);
        return;
    }
    let y0 = y.max(clip.top).max(0);
    let y1 = (y + a).min(clip.bottom);
    if y0 >= y1 {
        return;
    }
    for yy in y0..y1 {
        let dy_top = yy - y;
        let dy_bot = if topo_apenas { r } else { (y + a - 1) - yy };
        let recuo = recuo_canto(dy_top.min(dy_bot), r);
        preencher_clip(px, largura, x + recuo, yy, l - 2 * recuo, 1, cor, clip);
    }
}

fn caixa_arredondada_com_borda(
    px: &mut [u8],
    largura: i32,
    x: i32,
    y: i32,
    l: i32,
    a: i32,
    raio: i32,
    espessura: i32,
    borda: [u8; 3],
    fundo: [u8; 3],
    clip: RECT,
) {
    preencher_arredondado(px, largura, x, y, l, a, raio, borda, clip, false);
    let e = espessura.max(0);
    if l > 2 * e && a > 2 * e {
        preencher_arredondado(
            px,
            largura,
            x + e,
            y + e,
            l - 2 * e,
            a - 2 * e,
            (raio - e).max(1),
            fundo,
            clip,
            false,
        );
    }
}

fn desenhar_lupa(px: &mut [u8], largura: i32, r: RECT, cor: [u8; 3], clip: RECT) {
    let cx = r.left + (r.bottom - r.top) / 2 - 1;
    let cy = (r.top + r.bottom) / 2 - 1;
    let rad = ((r.bottom - r.top) as f32 * 0.22).round().max(3.0);
    let r_int = rad as i32 + 1;
    for dy in -r_int..=r_int {
        for dx in -r_int..=r_int {
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            if (dist - rad).abs() <= 0.65 {
                preencher_clip(px, largura, cx + dx, cy + dy, 1, 1, cor, clip);
            }
        }
    }
    let cabo = (rad * 0.7).round() as i32;
    let inicio = (rad * 0.68).round() as i32;
    for k in 0..=cabo {
        preencher_clip(px, largura, cx + inicio + k, cy + inicio + k, 2, 1, cor, clip);
    }
}

fn cor_ref_para_bgr(c: u32) -> [u8; 3] {
    [((c >> 16) & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, (c & 0xFF) as u8]
}

fn desenhar_cartoes(px: &mut [u8], e: &Estado, sujo: RECT) {
    let l = &e.layout;
    let p = paleta(e.escuro);
    preencher_clip(px, l.largura, sujo.left, sujo.top, sujo.right - sujo.left, sujo.bottom - sujo.top, p.fundo, sujo);

    let faixa_party = RECT {
        left: l.margem,
        top: l.party_topo,
        right: l.largura - l.margem,
        bottom: l.party_topo + l.party_a,
    };
    if rects_intersectam(sujo, faixa_party) {
        caixa_arredondada_com_borda(
            px,
            l.largura,
            faixa_party.left,
            faixa_party.top,
            faixa_party.right - faixa_party.left,
            faixa_party.bottom - faixa_party.top,
            l.raio_cartao,
            1,
            p.borda,
            p.painel,
            sujo,
        );
        for idx in 0..MAX_PETS {
            let r = retangulo_slot_party(l, idx);
            if !rects_intersectam(sujo, r) {
                continue;
            }
            let ocupado = idx < e.ativos.len();
            let sob = e.slot_sob_mouse == Some(idx);
            let focado_slot = e.zona == ZonaFoco::Party && e.slot_focado == idx;
            let (borda, fundo, esp) = if focado_slot {
                (p.foco, if ocupado { p.cartao } else { p.fundo }, l.borda_foco)
            } else if ocupado {
                (p.destaque_ativo, if sob { p.cartao_sob_mouse } else { p.cartao }, 1)
            } else {
                (
                    if sob { p.borda_busca } else { p.borda },
                    if sob { p.cartao_sob_mouse } else { p.fundo },
                    1,
                )
            };
            caixa_arredondada_com_borda(
                px,
                l.largura,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                l.raio_controle,
                esp,
                borda,
                fundo,
                sujo,
            );
            if ocupado && e.ativos.len() > 1 && e.slot_fechar_sob_mouse == Some(idx) {
                let rx = retangulo_fechar_slot_party(l, idx);
                preencher_arredondado(
                    px,
                    l.largura,
                    rx.left,
                    rx.top,
                    rx.right - rx.left,
                    rx.bottom - rx.top,
                    l.esc(3),
                    p.painel,
                    sujo,
                    false,
                );
            }
        }
    }

    let r_busca = retangulo_container_busca(l);
    if rects_intersectam(sujo, r_busca) {
        let (borda_b, esp_b) = if e.busca_focada || e.zona == ZonaFoco::Busca {
            (p.foco, l.borda_foco)
        } else {
            (p.borda_busca, 1)
        };
        caixa_arredondada_com_borda(
            px,
            l.largura,
            r_busca.left,
            r_busca.top,
            r_busca.right - r_busca.left,
            r_busca.bottom - r_busca.top,
            l.raio_controle,
            esp_b,
            borda_b,
            p.busca_fundo_bgr,
            sujo,
        );
        desenhar_lupa(px, l.largura, r_busca, cor_ref_para_bgr(p.texto_fraco), sujo);
        if !e.texto_busca.is_empty() && e.btn_limpar_busca_sob_mouse {
            let rx = retangulo_limpar_busca(l);
            preencher_arredondado(
                px,
                l.largura,
                rx.left,
                rx.top,
                rx.right - rx.left,
                rx.bottom - rx.top,
                l.esc(3),
                p.painel,
                sujo,
                false,
            );
        }
    }

    let r_importar = retangulo_btn_importar(l);
    if rects_intersectam(sujo, r_importar) {
        let (borda_i, fundo_i) = if e.btn_importar_sob_mouse {
            (p.destaque_ativo, p.cartao_sob_mouse)
        } else {
            (p.borda_busca, p.aba)
        };
        caixa_arredondada_com_borda(
            px,
            l.largura,
            r_importar.left,
            r_importar.top,
            r_importar.right - r_importar.left,
            r_importar.bottom - r_importar.top,
            l.raio_controle,
            1,
            borda_i,
            fundo_i,
            sujo,
        );
    }

    for (i, &cat) in Categoria::TODOS.iter().enumerate() {
        let r = retangulo_aba(l, i);
        if !rects_intersectam(sujo, r) {
            continue;
        }
        let ativa = e.categoria == cat;
        let focada_aba = e.zona == ZonaFoco::Abas && ativa;
        let (borda, cor, esp) = if focada_aba {
            (p.foco, p.aba_ativa, l.borda_foco)
        } else if ativa {
            (p.aba_ativa, p.aba_ativa, 1)
        } else if e.aba_sob_mouse == Some(cat) {
            (p.destaque_ativo, p.cartao_sob_mouse, 1)
        } else {
            (p.borda, p.aba, 1)
        };
        caixa_arredondada_com_borda(
            px,
            l.largura,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            l.raio_controle,
            esp,
            borda,
            cor,
            sujo,
        );
    }

    let clip_grade = RECT {
        left: sujo.left.max(0),
        top: sujo.top.max(l.topo_grade),
        right: sujo.right.min(l.largura),
        bottom: sujo.bottom.min(l.topo_grade + l.altura_grade),
    };
    if clip_grade.left < clip_grade.right && clip_grade.top < clip_grade.bottom {
        if e.visiveis.is_empty() && !e.itens.is_empty() {
            let r_btn = retangulo_limpar_filtros(l);
            if rects_intersectam(clip_grade, r_btn) {
                let (borda_l, fundo_l) = if e.btn_limpar_filtros_sob_mouse {
                    (p.destaque_ativo, p.cartao_sob_mouse)
                } else {
                    (p.borda_busca, p.aba)
                };
                caixa_arredondada_com_borda(
                    px,
                    l.largura,
                    r_btn.left,
                    r_btn.top,
                    r_btn.right - r_btn.left,
                    r_btn.bottom - r_btn.top,
                    l.raio_controle,
                    1,
                    borda_l,
                    fundo_l,
                    clip_grade,
                );
            }
        }

        for (ordem, &i) in e.visiveis.iter().enumerate() {
            let Some((x, y, _, _)) = retangulo(l, ordem, e.rolagem) else { continue };
            let card_rect = RECT { left: x, top: y, right: x + l.cartao_l, bottom: y + l.cartao_a };
            if !rects_intersectam(clip_grade, card_rect) {
                continue;
            }
            let item = &e.itens[i];
            let atual = item.id == e.atual || e.ativos.iter().any(|a| a == &item.id);
            let focado = e.focado == Some(ordem) && (e.zona == ZonaFoco::Grade || e.zona == ZonaFoco::Busca);
            let cor_fundo = if atual {
                p.cartao_atual
            } else if e.sob_mouse == Some(ordem) {
                p.cartao_sob_mouse
            } else {
                p.cartao
            };

            // Borda interna garante que a linha 0 nunca seja cortada no topo da grade.
            let esp_borda = if focado && e.zona == ZonaFoco::Grade {
                preencher_arredondado(px, l.largura, x, y, l.cartao_l, l.cartao_a, l.raio_cartao, p.foco, clip_grade, false);
                if atual {
                    let g = l.borda_foco;
                    preencher_arredondado(
                        px,
                        l.largura,
                        x + g,
                        y + g,
                        l.cartao_l - 2 * g,
                        l.cartao_a - 2 * g,
                        (l.raio_cartao - g).max(1),
                        p.destaque_ativo,
                        clip_grade,
                        false,
                    );
                    let total_esp = g + l.borda_atual;
                    preencher_arredondado(
                        px,
                        l.largura,
                        x + total_esp,
                        y + total_esp,
                        l.cartao_l - 2 * total_esp,
                        l.cartao_a - 2 * total_esp,
                        (l.raio_cartao - total_esp).max(1),
                        cor_fundo,
                        clip_grade,
                        false,
                    );
                    total_esp
                } else {
                    let g = l.borda_foco;
                    preencher_arredondado(
                        px,
                        l.largura,
                        x + g,
                        y + g,
                        l.cartao_l - 2 * g,
                        l.cartao_a - 2 * g,
                        (l.raio_cartao - g).max(1),
                        cor_fundo,
                        clip_grade,
                        false,
                    );
                    g
                }
            } else if atual {
                caixa_arredondada_com_borda(
                    px,
                    l.largura,
                    x,
                    y,
                    l.cartao_l,
                    l.cartao_a,
                    l.raio_cartao,
                    l.borda_atual,
                    p.destaque_ativo,
                    cor_fundo,
                    clip_grade,
                );
                l.borda_atual
            } else if focado {
                caixa_arredondada_com_borda(
                    px,
                    l.largura,
                    x,
                    y,
                    l.cartao_l,
                    l.cartao_a,
                    l.raio_cartao,
                    l.borda_foco,
                    p.borda_busca,
                    cor_fundo,
                    clip_grade,
                );
                l.borda_foco
            } else {
                caixa_arredondada_com_borda(
                    px,
                    l.largura,
                    x,
                    y,
                    l.cartao_l,
                    l.cartao_a,
                    l.raio_cartao,
                    1,
                    p.borda,
                    cor_fundo,
                    clip_grade,
                );
                1
            };

            preencher_arredondado(
                px,
                l.largura,
                x + esp_borda,
                y + esp_borda,
                l.cartao_l - 2 * esp_borda,
                l.tarja_cartucho,
                (l.raio_cartao - esp_borda).max(1),
                cor_universo(item.categoria),
                clip_grade,
                true,
            );

            let clip_cartao = RECT {
                left: clip_grade.left.max(x + esp_borda),
                top: clip_grade.top.max(y + esp_borda),
                right: clip_grade.right.min(x + l.cartao_l - esp_borda),
                bottom: clip_grade.bottom.min(y + l.cartao_a - esp_borda),
            };
            match &e.previa {
                Some(prev) if prev.indice_item == i => {
                    let q = prev.quadro();
                    let mx = x + (l.cartao_l - q.largura as i32) / 2;
                    let my = y + l.tarja_cartucho + 1 + ((l.mini_a as i32 - q.altura as i32).max(0) / 2);
                    colar_quadro(px, l.largura, q, mx, my, clip_cartao);
                }
                _ => match &e.minis[i] {
                    Some(mini) => {
                        let mx = x + (l.cartao_l - l.mini_l as i32) / 2;
                        let my = y + l.tarja_cartucho + 1;
                        colar(px, l.largura, mini, mx, my, clip_cartao);
                    }
                    None => {
                        // Placeholder nítido enquanto a miniatura carrega em segundo plano.
                        let ph_l = (l.mini_l as i32 * 3 / 5).max(16);
                        let ph_a = (l.mini_a as i32 * 3 / 5).max(16);
                        let ph_x = x + (l.cartao_l - ph_l) / 2;
                        let ph_y = y + l.tarja_cartucho + 1 + (l.mini_a as i32 - ph_a) / 2;
                        preencher_arredondado(px, l.largura, ph_x, ph_y, ph_l, ph_a, l.raio_cartao, p.painel, clip_cartao, false);
                    }
                },
            }
        }
    }

    if let Some((trilho, thumb, _)) = metricas_scroll(l, e.visiveis.len(), e.rolagem) {
        if rects_intersectam(sujo, trilho) {
            preencher_arredondado(
                px,
                l.largura,
                trilho.left,
                trilho.top,
                trilho.right - trilho.left,
                trilho.bottom - trilho.top,
                l.scrollbar_l / 2,
                p.scroll_trilho,
                sujo,
                false,
            );
            let cor_thumb = if e.arrastando_scroll.is_some() || e.thumb_sob_mouse {
                p.scroll_polegar_hover
            } else {
                p.scroll_polegar
            };
            preencher_arredondado(
                px,
                l.largura,
                thumb.left,
                thumb.top,
                thumb.right - thumb.left,
                thumb.bottom - thumb.top,
                l.scrollbar_l / 2,
                cor_thumb,
                sujo,
                false,
            );
        }
    }

    if e.toast.is_some() {
        let rt = retangulo_toast(l);
        if rects_intersectam(sujo, rt) {
            let erro = e.toast.as_ref().is_some_and(|t| t.erro);
            let (borda, fundo) = if erro {
                (p.toast_erro_borda, p.toast_erro_fundo)
            } else {
                (p.toast_ok_borda, p.toast_ok_fundo)
            };
            caixa_arredondada_com_borda(
                px,
                l.largura,
                rt.left,
                rt.top,
                rt.right - rt.left,
                rt.bottom - rt.top,
                l.raio_cartao,
                l.borda_foco,
                borda,
                fundo,
                sujo,
            );
        }
    }
}

/// Miniatura RGBA misturada pelo alfa sobre o que já está pintado.
fn colar(px: &mut [u8], largura: i32, mini: &RgbaImage, x: i32, y: i32, clip: RECT) {
    for (mx, my, p) in mini.enumerate_pixels() {
        let (xx, yy) = (x + mx as i32, y + my as i32);
        let [r, g, b, a] = p.0;
        if a == 0 || yy < clip.top || yy >= clip.bottom || xx < clip.left || xx >= clip.right || xx < 0 || xx >= largura {
            continue;
        }
        let o = ((yy * largura + xx) * 4) as usize;
        if a == 255 {
            px[o] = b;
            px[o + 1] = g;
            px[o + 2] = r;
        } else {
            let mistura = |fundo: u8, c: u8| ((c as u16 * a as u16 + fundo as u16 * (255 - a as u16) + 127) / 255) as u8;
            px[o] = mistura(px[o], b);
            px[o + 1] = mistura(px[o + 1], g);
            px[o + 2] = mistura(px[o + 2], r);
        }
    }
}

/// Quadro do atlas (BGRA com alfa pré-multiplicado, mesma ordem de canais do DIB) com recorte horizontal e vertical.
fn colar_quadro(px: &mut [u8], largura: i32, q: &Quadro, x: i32, y: i32, clip: RECT) {
    let x_ini = clip.left.max(0).max(x);
    let x_fim = clip.right.min(largura).min(x + q.largura as i32);
    let y_ini = clip.top.max(0).max(y);
    let y_fim = clip.bottom.min(y + q.altura as i32);
    if x_ini >= x_fim || y_ini >= y_fim {
        return;
    }
    for yy in y_ini..y_fim {
        let my = (yy - y) as u32;
        for xx in x_ini..x_fim {
            let mx = (xx - x) as u32;
            let os = ((my * q.largura + mx) * 4) as usize;
            let [b, g, r, a] = [q.bgra[os], q.bgra[os + 1], q.bgra[os + 2], q.bgra[os + 3]];
            if a == 0 {
                continue;
            }
            let o = ((yy * largura + xx) * 4) as usize;
            if a == 255 {
                px[o] = b;
                px[o + 1] = g;
                px[o + 2] = r;
            } else {
                let resto = 255 - a as u16;
                px[o] = (b as u16 + (px[o] as u16 * resto) / 255) as u8;
                px[o + 1] = (g as u16 + (px[o + 1] as u16 * resto) / 255) as u8;
                px[o + 2] = (r as u16 + (px[o + 2] as u16 * resto) / 255) as u8;
            }
        }
    }
}

unsafe fn escrever_nomes(dc: HDC, e: &Estado, sujo: RECT) {
    let l = &e.layout;
    let p = paleta(e.escuro);
    let antiga = SelectObject(dc, e.fonte_bold);
    SetBkMode(dc, TRANSPARENT as i32);

    let faixa_party = RECT {
        left: l.margem,
        top: l.party_topo,
        right: l.largura - l.margem,
        bottom: l.party_topo + l.party_a,
    };
    if rects_intersectam(sujo, faixa_party) {
        SetTextColor(dc, p.texto);
        let mut r_party = RECT {
            left: l.margem + 8,
            top: l.party_topo + 2,
            right: l.margem + l.party_rotulo_l - 4,
            bottom: l.party_topo + l.party_a - 2,
        };
        let mut t_party = w(&format!("PARTY {}/{} · {} PETS", e.ativos.len(), MAX_PETS, e.itens.len()));
        DrawTextW(dc, t_party.as_mut_ptr(), -1, &mut r_party, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

        SelectObject(dc, e.fonte);
        for idx in 0..MAX_PETS {
            let mut r = retangulo_slot_party(l, idx);
            if !rects_intersectam(sujo, r) {
                continue;
            }
            let tem_fechar = idx < e.ativos.len() && e.ativos.len() > 1;
            let r_fechar = retangulo_fechar_slot_party(l, idx);
            r.left += 4;
            r.right = if tem_fechar { r_fechar.left - 2 } else { r.right - 4 };
            let rotulo = match e.ativos.get(idx) {
                Some(id) => {
                    SetTextColor(dc, p.texto);
                    let nome = e.itens.iter().find(|it| &it.id == id).map(|it| it.nome.as_str()).unwrap_or(id.as_str());
                    format!("P{} {nome}", idx + 1)
                }
                None => {
                    SetTextColor(dc, p.texto_fraco);
                    format!("+ P{}", idx + 1)
                }
            };
            let mut t = w(&rotulo);
            DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            if tem_fechar {
                SetTextColor(dc, if e.slot_fechar_sob_mouse == Some(idx) { p.texto } else { p.texto_fraco });
                let mut rx = r_fechar;
                let mut tx = w("×");
                DrawTextW(dc, tx.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
        }
    }

    if !e.texto_busca.is_empty() {
        let mut rx = retangulo_limpar_busca(l);
        if rects_intersectam(sujo, rx) {
            SelectObject(dc, e.fonte);
            SetTextColor(dc, if e.btn_limpar_busca_sob_mouse { p.texto } else { p.texto_fraco });
            let mut tx = w("×");
            DrawTextW(dc, tx.as_mut_ptr(), -1, &mut rx, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }

    let mut r_importar = retangulo_btn_importar(l);
    if rects_intersectam(sujo, r_importar) {
        SelectObject(dc, e.fonte);
        SetTextColor(dc, p.texto);
        let mut ti = w("Importar…");
        DrawTextW(dc, ti.as_mut_ptr(), -1, &mut r_importar, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    for (i, &cat) in Categoria::TODOS.iter().enumerate() {
        let mut r = retangulo_aba(l, i);
        if !rects_intersectam(sujo, r) {
            continue;
        }
        r.left += 2;
        r.right -= 2;
        let ativa = e.categoria == cat;
        SelectObject(dc, if ativa { e.fonte_bold } else { e.fonte });
        SetTextColor(dc, if ativa { p.aba_texto_ativo } else { p.texto });
        let mut t = w(&rotulo_aba(&e.itens, cat));
        DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    let grade_rect = RECT {
        left: 0,
        top: l.topo_grade,
        right: l.largura,
        bottom: l.topo_grade + l.altura_grade,
    };
    if rects_intersectam(sujo, grade_rect) {
        SelectObject(dc, e.fonte);
        let corte = CreateRectRgn(sujo.left, sujo.top.max(l.topo_grade), sujo.right, sujo.bottom.min(l.topo_grade + l.altura_grade));
        SelectClipRgn(dc, corte);
        if e.visiveis.is_empty() {
            SetTextColor(dc, p.texto_fraco);
            let mut r = RECT { left: l.margem, top: l.topo_grade + l.esc(40), right: l.largura - l.margem, bottom: l.topo_grade + l.esc(78) };
            let msg = if e.itens.is_empty() {
                "No entities installed — drag a .zip or click Import…"
            } else {
                "No entities found for these filters"
            };
            let mut t = w(msg);
            DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            if !e.itens.is_empty() {
                let mut r_btn = retangulo_limpar_filtros(l);
                if rects_intersectam(sujo, r_btn) {
                    SetTextColor(dc, p.texto);
                    let mut tb = w("Limpar filtros");
                    DrawTextW(dc, tb.as_mut_ptr(), -1, &mut r_btn, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
            }
        } else {
            SetTextColor(dc, p.texto);
            for (ordem, &i) in e.visiveis.iter().enumerate() {
                let Some((x, y, _, _)) = retangulo(l, ordem, e.rolagem) else { continue };
                let mut r = RECT {
                    left: x + 4,
                    top: y + l.cartao_a - l.nome_a,
                    right: x + l.cartao_l - 4,
                    bottom: y + l.cartao_a - 2,
                };
                if !rects_intersectam(sujo, r) {
                    continue;
                }
                let item = &e.itens[i];
                let atual = item.id == e.atual || e.ativos.iter().any(|a| a == &item.id);
                SelectObject(dc, if atual { e.fonte_bold } else { e.fonte });
                let rotulo = if item.danca { format!("{} ♪", item.nome) } else { item.nome.clone() };
                let mut t = w(&rotulo);
                DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_EDITCONTROL);
            }
        }
        SelectClipRgn(dc, null_mut());
        DeleteObject(corte);
    }

    if let Some(ref toast) = e.toast {
        let mut rt = retangulo_toast(l);
        if rects_intersectam(sujo, rt) {
            rt.left += l.esc(12);
            rt.right -= l.esc(12);
            SelectObject(dc, e.fonte_bold);
            SetTextColor(dc, if toast.erro { p.toast_erro_texto } else { p.toast_ok_texto });
            let mut tt = w(&toast.texto);
            DrawTextW(dc, tt.as_mut_ptr(), -1, &mut rt, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    SelectObject(dc, antiga);
}

#[cfg(test)]
mod testes {
    use super::*;

    fn layout_96() -> LayoutGaleria {
        LayoutGaleria::para_dpi(96, 1920, 1080)
    }

    fn luminancia_relativa(r: u8, g: u8, b: u8) -> f64 {
        let canal = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * canal(r) + 0.7152 * canal(g) + 0.0722 * canal(b)
    }

    fn razao_contraste_bgr(a: [u8; 3], b: [u8; 3]) -> f64 {
        let la = luminancia_relativa(a[2], a[1], a[0]);
        let lb = luminancia_relativa(b[2], b[1], b[0]);
        let (maior, menor) = if la >= lb { (la, lb) } else { (lb, la) };
        (maior + 0.05) / (menor + 0.05)
    }

    fn razao_contraste_colorref_bgr(texto_cr: u32, fundo_bgr: [u8; 3]) -> f64 {
        razao_contraste_bgr(cor_ref_para_bgr(texto_cr), fundo_bgr)
    }

    #[test]
    fn cartao_sob_o_mouse_considera_rolagem_e_espacos() {
        let l = layout_96();
        let (x0, y0) = (l.margem + 5, l.topo_grade + 5);
        assert_eq!(cartao_no_ponto(&l, x0, y0, 0, 20), Some(0));
        assert_eq!(cartao_no_ponto(&l, x0 + l.cartao_l + l.espaco, y0, 0, 20), Some(1));
        assert_eq!(cartao_no_ponto(&l, x0 + l.cartao_l + 2, y0, 0, 20), None, "no vão entre cartões");
        assert_eq!(cartao_no_ponto(&l, x0, y0, l.cartao_a + l.espaco, 20), Some(l.colunas as usize), "rolado uma linha");
        assert_eq!(cartao_no_ponto(&l, x0, y0 - 20, 0, 20), None, "acima da grade (busca)");
    }

    #[test]
    fn cartao_alem_do_fim_da_lista_nao_conta() {
        let l = layout_96();
        assert_eq!(cartao_no_ponto(&l, l.margem + l.cartao_l + l.espaco + 5, l.topo_grade + 5, 0, 1), None);
    }

    #[test]
    fn rolagem_so_quando_passa_de_quatro_linhas() {
        let l = layout_96();
        assert_eq!(rolagem_maxima(&l, 24), 0);
        assert_eq!(rolagem_maxima(&l, 25), l.cartao_a + l.espaco);
        assert_eq!(rolagem_maxima(&l, 0), 0);
    }

    #[test]
    fn cartao_fora_da_vista_nao_e_desenhado() {
        let l = layout_96();
        assert!(retangulo(&l, 0, 0).is_some());
        assert!(retangulo(&l, 0, l.cartao_a + 1).is_none());
        assert!(retangulo(&l, 4 * l.colunas as usize, 0).is_none());
    }

    #[test]
    fn retangulo_do_cartao_inclui_borda_e_recorta_na_grade() {
        let l = layout_96();
        let r = retangulo_cartao(&l, 0, 0).unwrap();
        assert_eq!(
            (r.left, r.top, r.right, r.bottom),
            (l.margem - l.borda_atual, l.topo_grade, l.margem + l.cartao_l + l.borda_atual, l.topo_grade + l.cartao_a + l.borda_atual)
        );
        let parcial = retangulo_cartao(&l, 0, l.cartao_a / 2).unwrap();
        assert_eq!(parcial.top, l.topo_grade);
        assert!(parcial.bottom > parcial.top);
        assert!(retangulo_cartao(&l, 0, l.cartao_a + l.borda_atual).is_none());
        assert!(retangulo_cartao(&l, 4 * l.colunas as usize, 0).is_none());
    }

    #[test]
    fn aba_no_ponto_detecta_cada_categoria_e_ignora_espacos() {
        let l = layout_96();
        for (i, &cat) in Categoria::TODOS.iter().enumerate() {
            let r = retangulo_aba(&l, i);
            assert!(r.right - r.left >= 100 && r.right <= l.largura - l.margem);
            assert_eq!(aba_no_ponto(&l, r.left + 4, r.top + 4), Some(cat));
            assert_eq!(aba_no_ponto(&l, r.left + 4, r.top - 1), None);
            assert_eq!(aba_no_ponto(&l, r.left + 4, r.bottom), None);
            if i + 1 < Categoria::TODOS.len() {
                assert_eq!(aba_no_ponto(&l, r.right + 1, r.top + 4), None, "vão entre abas");
            }
        }
    }

    #[test]
    fn filtro_de_categoria_na_galeria_combina_com_busca() {
        let p = crate::teste_util::pasta_temp("gal-cat");
        for (id, json) in [
            ("demo-bot", r#"{"displayName":"Demo Bot","spritesheetPath":"f.webp","category":"robots"}"#),
            ("servo-unit", r#"{"displayName":"Servo Unit","spritesheetPath":"f.webp","category":"robots"}"#),
            ("demo-orb", r#"{"displayName":"Demo Orb","spritesheetPath":"f.webp","category":"geometric"}"#),
        ] {
            std::fs::create_dir_all(p.join(id)).unwrap();
            std::fs::write(p.join(id).join("pet.json"), json).unwrap();
        }
        let itens = catalogo::listar(&p);
        assert_eq!(catalogo::filtrar_categoria(&itens, Categoria::Robots, "").len(), 2);
        assert_eq!(catalogo::filtrar_categoria(&itens, Categoria::Robots, "servo").len(), 1);
        assert_eq!(catalogo::filtrar_categoria(&itens, Categoria::Geometric, "servo").len(), 0);
        assert_eq!(catalogo::filtrar_categoria(&itens, Categoria::Todos, "").len(), 3);
    }

    #[test]
    fn party_slots_cabem_na_faixa_superior_sem_sobreposicao() {
        let l = layout_96();
        let mut ultimo_x = l.margem + l.party_rotulo_l - 1;
        for idx in 0..MAX_PETS {
            let r = retangulo_slot_party(&l, idx);
            assert!(r.left > ultimo_x, "slot {idx} invadiu o anterior");
            assert!(r.right < l.largura - l.margem, "slot {idx} passou da margem direita");
            assert_eq!(slot_party_no_ponto(&l, (r.left + r.right) / 2, (r.top + r.bottom) / 2), Some(idx));
            ultimo_x = r.right;
        }
        assert_eq!(slot_party_no_ponto(&l, l.margem + 10, l.party_topo + 10), None);
    }

    #[test]
    fn cor_universo_diferencia_categorias_principais() {
        let cores = [
            cor_universo(Categoria::Geometric),
            cor_universo(Categoria::Robots),
            cor_universo(Categoria::Minimal),
            cor_universo(Categoria::Abstract),
            cor_universo(Categoria::Custom),
        ];
        for (i, a) in cores.iter().enumerate() {
            for (j, b) in cores.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b);
                }
            }
        }
    }

    #[test]
    fn layout_escala_para_dpi_nativo_sem_corte_e_ajusta_linhas() {
        let l96 = LayoutGaleria::para_dpi(96, 1920, 1080);
        let l120 = LayoutGaleria::para_dpi(120, 1920, 1030);
        let l144 = LayoutGaleria::para_dpi(144, 1920, 1030);
        let l192 = LayoutGaleria::para_dpi(192, 1920, 1030);
        assert_eq!((l96.mini_l, l96.mini_a), (96, 104));
        assert_eq!((l120.mini_l, l120.mini_a), (120, 130));
        assert_eq!((l144.mini_l, l144.mini_a), (144, 156));
        assert_eq!((l192.mini_l, l192.mini_a), (192, 208));
        assert_eq!((l120.colunas, l120.linhas_visiveis), (6, 4));
        assert!(l144.altura + 70 <= 1030);
        assert!(l192.altura < 1030 && l192.largura <= 1920);
        assert!(l192.linhas_visiveis < 4, "200% DPI em tela 1080p precisa reduzir linhas para não cortar");
        assert_eq!(l96.fonte_px, l96.fonte_titulo_px, "fonte regular e bold devem ter o mesmo tamanho");
    }

    #[test]
    fn rotulo_aba_mostra_contagem_por_categoria() {
        let p = crate::teste_util::pasta_temp("gal-rotulo-aba");
        for (id, json) in [
            ("demo-bot", r#"{"displayName":"Demo Bot","spritesheetPath":"f.webp","category":"robots"}"#),
            ("demo-orb", r#"{"displayName":"Demo Orb","spritesheetPath":"f.webp","category":"geometric"}"#),
            ("hex-prism", r#"{"displayName":"Hex Prism","spritesheetPath":"f.webp","category":"geometric"}"#),
        ] {
            std::fs::create_dir_all(p.join(id)).unwrap();
            std::fs::write(p.join(id).join("pet.json"), json).unwrap();
        }
        let itens = catalogo::listar(&p);
        assert_eq!(rotulo_aba(&itens, Categoria::Todos), "All (3)");
        assert_eq!(rotulo_aba(&itens, Categoria::Geometric), "Geometric (2)");
        assert_eq!(rotulo_aba(&itens, Categoria::Robots), "Robots (1)");
        assert_eq!(rotulo_aba(&itens, Categoria::Minimal), "Minimal (0)");
    }

    #[test]
    fn navegacao_teclado_setas_home_end_e_pagina() {
        assert_eq!(mover_foco_grade(None, TeclaNav::Direita, 0, 6, 4), None);
        assert_eq!(mover_foco_grade(None, TeclaNav::Baixo, 30, 6, 4), Some(0));
        assert_eq!(mover_foco_grade(Some(0), TeclaNav::Esquerda, 30, 6, 4), Some(0));
        assert_eq!(mover_foco_grade(Some(0), TeclaNav::Direita, 30, 6, 4), Some(1));
        assert_eq!(mover_foco_grade(Some(1), TeclaNav::Baixo, 30, 6, 4), Some(7));
        assert_eq!(mover_foco_grade(Some(7), TeclaNav::Cima, 30, 6, 4), Some(1));
        assert_eq!(mover_foco_grade(Some(12), TeclaNav::Inicio, 30, 6, 4), Some(0));
        assert_eq!(mover_foco_grade(Some(12), TeclaNav::Fim, 30, 6, 4), Some(29));
        assert_eq!(mover_foco_grade(Some(0), TeclaNav::PaginaAbaixo, 30, 6, 4), Some(24));
        assert_eq!(mover_foco_grade(Some(24), TeclaNav::PaginaAbaixo, 30, 6, 4), Some(29));
        assert_eq!(mover_foco_grade(Some(25), TeclaNav::PaginaAcima, 30, 6, 4), Some(1));

        let l = layout_96();
        let rol = garantir_foco_visivel(&l, 29, 0, 30);
        assert_eq!(rol, rolagem_maxima(&l, 30));
        assert_eq!(garantir_foco_visivel(&l, 0, rol, 30), 0);
    }

    #[test]
    fn acumulador_roda_preserva_sub_entailes_do_touchpad() {
        let mut acum = 0;
        let passo = 75;
        let max = 400;
        let mut rolagem = 0;
        for _ in 0..8 {
            rolagem = acumular_roda(&mut acum, -15, passo, rolagem, max);
        }
        assert_eq!(rolagem, passo, "8 eventos de -15 (total -120) devem somar um passo exato");
        assert_eq!(acum, 0);

        // Micro-delta (-1) acumula até atingir 1 pixel e retorna no sentido oposto.
        let r1 = acumular_roda(&mut acum, -1, passo, 100, max);
        assert_eq!(r1, 100);
        let r2 = acumular_roda(&mut acum, -1, passo, r1, max);
        assert_eq!(r2, 101);
        let r3 = acumular_roda(&mut acum, 120, passo, 50, max);
        assert_eq!(r3, 0);
        assert_eq!(acum, 0, "bater no limite zera o resto acumulado");
    }

    #[test]
    fn matematica_da_barra_de_rolagem_calcula_polegar_e_arrasto() {
        let l = layout_96();
        assert!(metricas_scroll(&l, 24, 0).is_none());
        let (trilho, thumb_topo, max) = metricas_scroll(&l, 48, 0).unwrap();
        assert_eq!(thumb_topo.top, trilho.top);
        let thumb_a = thumb_topo.bottom - thumb_topo.top;
        assert!(thumb_a >= l.esc(24) && thumb_a < (trilho.bottom - trilho.top));

        let (_, thumb_fim, _) = metricas_scroll(&l, 48, max).unwrap();
        assert_eq!(thumb_fim.bottom, trilho.bottom);

        assert_eq!(thumb_y_para_rolagem(&l, trilho.top, thumb_a, max), 0);
        assert_eq!(thumb_y_para_rolagem(&l, trilho.bottom - thumb_a, thumb_a, max), max);
    }

    #[test]
    fn party_hit_test_distingue_remover_focar_e_adicionar() {
        let l = layout_96();
        let r0 = retangulo_slot_party(&l, 0);
        let rx0 = retangulo_fechar_slot_party(&l, 0);
        // Com 2 ativos: clicar no × remove, clicar no corpo foca, clicar em slot vazio adiciona.
        assert_eq!(hit_test_party(&l, 2, (rx0.left + rx0.right) / 2, (rx0.top + rx0.bottom) / 2), Some(AcaoParty::Remover(0)));
        assert_eq!(hit_test_party(&l, 2, r0.left + 6, (r0.top + r0.bottom) / 2), Some(AcaoParty::Focar(0)));
        let r2 = retangulo_slot_party(&l, 2);
        assert_eq!(hit_test_party(&l, 2, (r2.left + r2.right) / 2, (r2.top + r2.bottom) / 2), Some(AcaoParty::Adicionar));

        // Com apenas 1 ativo: não há × (nem na borda direita), apenas Focar(0) ou Adicionar nos vazios.
        assert_eq!(hit_test_party(&l, 1, (rx0.left + rx0.right) / 2, (rx0.top + rx0.bottom) / 2), Some(AcaoParty::Focar(0)));
        let r1 = retangulo_slot_party(&l, 1);
        assert_eq!(hit_test_party(&l, 1, (r1.left + r1.right) / 2, (r1.top + r1.bottom) / 2), Some(AcaoParty::Adicionar));
    }

    #[test]
    fn contraste_wcag_aa_para_todos_tokens() {
        for (nome, p) in [("CLARA", &CLARA), ("ESCURA", &ESCURA)] {
            assert!(
                razao_contraste_colorref_bgr(p.texto, p.fundo) >= 4.5,
                "{nome}: texto vs fundo"
            );
            assert!(
                razao_contraste_colorref_bgr(p.texto, p.painel) >= 4.5,
                "{nome}: texto vs painel"
            );
            assert!(
                razao_contraste_colorref_bgr(p.texto, p.cartao) >= 4.5,
                "{nome}: texto vs cartao"
            );
            assert!(
                razao_contraste_colorref_bgr(p.texto, p.cartao_atual) >= 4.5,
                "{nome}: texto vs cartao_atual"
            );
            assert!(
                razao_contraste_colorref_bgr(p.texto_fraco, p.cartao) >= 4.5,
                "{nome}: texto_fraco vs cartao"
            );
            assert!(
                razao_contraste_colorref_bgr(p.texto_fraco, p.painel) >= 4.5,
                "{nome}: texto_fraco vs painel"
            );
            assert!(
                razao_contraste_colorref_bgr(p.busca_texto, p.busca_fundo_bgr) >= 4.5,
                "{nome}: busca_texto vs busca_fundo"
            );
            let r_aba = razao_contraste_colorref_bgr(p.aba_texto_ativo, p.aba_ativa);
            assert!(r_aba >= 4.5, "{nome}: aba_texto_ativo vs aba_ativa = {r_aba:.2}");
            assert!(
                razao_contraste_colorref_bgr(p.toast_ok_texto, p.toast_ok_fundo) >= 4.5,
                "{nome}: toast_ok"
            );
            assert!(
                razao_contraste_colorref_bgr(p.toast_erro_texto, p.toast_erro_fundo) >= 4.5,
                "{nome}: toast_erro"
            );
            assert!(
                razao_contraste_bgr(p.foco, p.cartao) >= 3.0,
                "{nome}: foco vs cartao"
            );
            assert!(
                razao_contraste_bgr(p.destaque_ativo, p.cartao) >= 3.0,
                "{nome}: destaque_ativo vs cartao"
            );
        }
        let r_escura_aba = razao_contraste_colorref_bgr(ESCURA.aba_texto_ativo, ESCURA.aba_ativa);
        assert!(r_escura_aba >= 5.69, "ESCURA aba_ativa (#7C3AED) contraste={r_escura_aba:.2}");
    }

    #[test]
    fn cache_lru_previas_promove_acesso_e_descarta_menos_recente() {
        let mut cache = CachePrevias::novo(3);
        cache.inserir("a".into(), 1);
        cache.inserir("b".into(), 2);
        cache.inserir("c".into(), 3);
        assert_eq!(cache.obter("a"), Some(1));
        cache.inserir("d".into(), 4);
        assert_eq!(cache.obter("b"), None, "b era o menos recente e deve sair");
        assert_eq!(cache.obter("a"), Some(1));
        assert_eq!(cache.obter("c"), Some(3));
        assert_eq!(cache.obter("d"), Some(4));
    }

    #[test]
    fn preencher_e_colar_quadro_respeitam_recorte_sem_vazar() {
        let mut px = vec![0u8; 20 * 10 * 4];
        let clip = RECT { left: 4, top: 2, right: 10, bottom: 7 };
        preencher_clip(&mut px, 20, 0, 0, 20, 10, [0x11, 0x22, 0x33], clip);
        for yy in 0..10 {
            for xx in 0..20 {
                let o = ((yy * 20 + xx) * 4) as usize;
                let esperado = if xx >= 4 && xx < 10 && yy >= 2 && yy < 7 {
                    [0x11, 0x22, 0x33, 0xFF]
                } else {
                    [0, 0, 0, 0]
                };
                assert_eq!(&px[o..o + 4], &esperado, "pixel ({xx}, {yy})");
            }
        }

        // Quadro maior que o cartão não vaza além de clip e pula alpha == 0.
        let mut px2 = vec![0u8; 10 * 4 * 4];
        let mut q = Quadro { largura: 6, altura: 2, bgra: vec![0; 6 * 2 * 4] };
        for mx in 0..6 {
            let o = mx * 4;
            if mx == 0 {
                q.bgra[o..o + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                q.bgra[o..o + 4].copy_from_slice(&[10, 20, 30, 255]);
            }
        }
        colar_quadro(&mut px2, 10, &q, 1, 1, RECT { left: 1, top: 1, right: 4, bottom: 3 });
        assert_eq!(&px2[((1 * 10 + 1) * 4)..((1 * 10 + 1) * 4 + 4)], &[0, 0, 0, 0], "alpha 0 pulado");
        assert_eq!(&px2[((1 * 10 + 2) * 4)..((1 * 10 + 2) * 4 + 3)], &[10, 20, 30]);
        assert_eq!(&px2[((1 * 10 + 4) * 4)..((1 * 10 + 4) * 4 + 4)], &[0, 0, 0, 0], "recorte horizontal impede vazar");
    }

    #[test]
    fn ciclo_zonas_e_controles_busca_sem_sobreposicao() {
        let mut z = ZonaFoco::Busca;
        z = z.proxima(false);
        assert_eq!(z, ZonaFoco::Abas);
        z = z.proxima(false);
        assert_eq!(z, ZonaFoco::Grade);
        z = z.proxima(false);
        assert_eq!(z, ZonaFoco::Party);
        z = z.proxima(false);
        assert_eq!(z, ZonaFoco::Busca);
        assert_eq!(z.proxima(true), ZonaFoco::Party);

        let l = layout_96();
        let cb = retangulo_container_busca(&l);
        let bi = retangulo_btn_importar(&l);
        let cl = retangulo_limpar_busca(&l);
        assert!(cb.right < bi.left);
        assert!(cl.left > cb.left && cl.right <= cb.right);
    }
}
