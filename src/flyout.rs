//! Flyout persistente estilo Windows 11 Quick Settings para controle rápido da bandeja.
//! Usa superfície DIB 32 bits com ClearType, cantos arredondados via DWM, DPI Per-Monitor V2,
//! tema claro/escuro adaptativo (WCAG AA) e persistência ao clicar em toggles/segmentos/party.

use crate::bandeja::{self, Comando, EstadoMenu, ID_ICONE};
use crate::config::MAX_PETS;
use crate::janela::{self, EventoEntrada};
use crate::sistema::{self, w, Area};
use crate::tema;
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Once;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconGetRect, NOTIFYICONIDENTIFIER};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static CLASSE_FLYOUT: Once = Once::new();
static CLASSE_FLYOUT_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

const JANELA_FLYOUT_ESTILO: u32 = WS_POPUP | WS_CLIPCHILDREN;
const JANELA_FLYOUT_EX: u32 = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
const WM_MOUSELEAVE: u32 = 0x02A3;
const GUARDA_REABERTURA: Duration = Duration::from_millis(200);
const LARGURA_BASE_DP: i32 = 320;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlvoHit {
    RemoverPet(usize),
    AdicionarPet,
    SegmentoEscala(usize),
    Toggle(usize),
    Acao(AcaoRodape),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AcaoRodape {
    Galeria,
    Comemorar,
    Importar,
    Pausar,
    Sair,
}

#[derive(Clone, Copy, Debug)]
struct ItemToggle {
    comando: Comando,
    rotulo: &'static str,
}

const TOGGLES: [ItemToggle; 7] = [
    ItemToggle { comando: Comando::SentarJanela, rotulo: "Sentar na janela" },
    ItemToggle { comando: Comando::ModoFoco, rotulo: "Modo foco" },
    ItemToggle { comando: Comando::Fantasma, rotulo: "Modo fantasma" },
    ItemToggle { comando: Comando::Cantinho, rotulo: "Ficar no cantinho" },
    ItemToggle { comando: Comando::AtalhoComemorar, rotulo: "Atalho Ctrl+Alt+G" },
    ItemToggle { comando: Comando::MinimizarBandeja, rotulo: "Minimizar na bandeja" },
    ItemToggle { comando: Comando::IniciarComWindows, rotulo: "Abrir com o Windows" },
];

const INDICE_TOGGLE_ATALHO: usize = 4;

fn valor_toggle(estado: &EstadoMenu, idx: usize) -> bool {
    match idx {
        0 => estado.sentar_janela,
        1 => estado.modo_foco,
        2 => estado.fantasma,
        3 => estado.cantinho,
        4 => estado.atalho_comemorar,
        5 => estado.minimizar_para_bandeja,
        6 => estado.iniciar_com_windows,
        _ => false,
    }
}

fn comando_fecha_flyout(cmd: Comando) -> bool {
    matches!(
        cmd,
        Comando::Galeria | Comando::AdicionarPet | Comando::ImportarPacote | Comando::Sair
    )
}

fn deve_suprimir_reabertura(ultimo_fechamento_inativo: Option<Instant>, agora: Instant) -> bool {
    ultimo_fechamento_inativo.is_some_and(|t| agora.saturating_duration_since(t) < GUARDA_REABERTURA)
}

/// Cores em RGB (`[r, g, b]`), convertidas para BGR no DIB e `0x00BBGGRR` no GDI/DWM.
#[derive(Clone, Copy, Debug)]
struct PaletaFlyout {
    fundo: [u8; 3],
    cartao: [u8; 3],
    cartao_hover: [u8; 3],
    trilha: [u8; 3],
    borda: [u8; 3],
    destaque: [u8; 3],
    destaque_hover: [u8; 3],
    destaque_texto: [u8; 3],
    texto: [u8; 3],
    texto_fraco: [u8; 3],
    toggle_off: [u8; 3],
    toggle_borda_off: [u8; 3],
    knob: [u8; 3],
    status_ativo_fundo: [u8; 3],
    status_ativo_texto: [u8; 3],
    status_pausado_fundo: [u8; 3],
    status_pausado_texto: [u8; 3],
    erro_texto: [u8; 3],
    perigo_fundo: [u8; 3],
    perigo_hover: [u8; 3],
    perigo_texto: [u8; 3],
}

const PALETA_ESCURA: PaletaFlyout = PaletaFlyout {
    fundo: [0x1C, 0x1C, 0x1F],
    cartao: [0x27, 0x27, 0x2B],
    cartao_hover: [0x33, 0x33, 0x39],
    trilha: [0x20, 0x20, 0x24],
    borda: [0x45, 0x45, 0x4E],
    destaque: [0x7C, 0x3A, 0xED],
    destaque_hover: [0x6D, 0x28, 0xD9],
    destaque_texto: [0xFF, 0xFF, 0xFF],
    texto: [0xF4, 0xF4, 0xF5],
    texto_fraco: [0xB4, 0xB4, 0xBC],
    toggle_off: [0x72, 0x72, 0x7E],
    toggle_borda_off: [0x94, 0x94, 0xA0],
    knob: [0xFF, 0xFF, 0xFF],
    status_ativo_fundo: [0x14, 0x53, 0x2D],
    status_ativo_texto: [0xBB, 0xF7, 0xD0],
    status_pausado_fundo: [0x78, 0x35, 0x0F],
    status_pausado_texto: [0xFD, 0xE6, 0x8A],
    erro_texto: [0xFC, 0xA5, 0xA5],
    perigo_fundo: [0x7F, 0x1D, 0x1D],
    perigo_hover: [0x99, 0x1B, 0x1B],
    perigo_texto: [0xFF, 0xFF, 0xFF],
};

const PALETA_CLARA: PaletaFlyout = PaletaFlyout {
    fundo: [0xF5, 0xF5, 0xF7],
    cartao: [0xFF, 0xFF, 0xFF],
    cartao_hover: [0xEC, 0xEC, 0xF2],
    trilha: [0xE6, 0xE6, 0xEE],
    borda: [0xC4, 0xC4, 0xCF],
    destaque: [0x6D, 0x28, 0xD9],
    destaque_hover: [0x5B, 0x21, 0xB6],
    destaque_texto: [0xFF, 0xFF, 0xFF],
    texto: [0x18, 0x18, 0x1B],
    texto_fraco: [0x52, 0x52, 0x5B],
    toggle_off: [0x76, 0x76, 0x82],
    toggle_borda_off: [0x5E, 0x5E, 0x6A],
    knob: [0xFF, 0xFF, 0xFF],
    status_ativo_fundo: [0xDC, 0xFC, 0xE7],
    status_ativo_texto: [0x14, 0x53, 0x2D],
    status_pausado_fundo: [0xFE, 0xF3, 0xC7],
    status_pausado_texto: [0x78, 0x35, 0x0F],
    erro_texto: [0xB9, 0x1C, 0x1C],
    perigo_fundo: [0xFE, 0xE2, 0xE2],
    perigo_hover: [0xFE, 0xCA, 0xCA],
    perigo_texto: [0x99, 0x1B, 0x1B],
};

fn paleta(escuro: bool) -> &'static PaletaFlyout {
    if escuro {
        &PALETA_ESCURA
    } else {
        &PALETA_CLARA
    }
}

fn colorref(rgb: [u8; 3]) -> u32 {
    (rgb[0] as u32) | ((rgb[1] as u32) << 8) | ((rgb[2] as u32) << 16)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ret {
    x: i32,
    y: i32,
    l: i32,
    a: i32,
}

impl Ret {
    fn contem(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.l && py >= self.y && py < self.y + self.a
    }

    fn para_rect(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.l,
            bottom: self.y + self.a,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChipParty {
    ret: Ret,
    fechar_ret: Option<Ret>,
    uid: usize,
    nome: String,
    indice_slot: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LayoutFlyout {
    dpi: u32,
    largura: i32,
    altura: i32,
    margem: i32,
    raio: i32,
    gap_ancora: i32,
    titulo_ret: Ret,
    status_pill_ret: Ret,
    telemetria_ret: Ret,
    party_rotulo_ret: Ret,
    chips_party: Vec<ChipParty>,
    adicionar_ret: Option<Ret>,
    pode_adicionar: bool,
    tamanho_rotulo_ret: Ret,
    tamanho_trilha_ret: Ret,
    segmentos_escala: [Ret; 4],
    toggles_cartao_ret: Ret,
    toggles_ret: [Ret; 7],
    switches_ret: [Ret; 7],
    atalho_erro_ret: Option<Ret>,
    botoes_rodape: [(AcaoRodape, Ret); 5],
    fonte_titulo_px: i32,
    fonte_corpo_px: i32,
    fonte_pequena_px: i32,
}

impl LayoutFlyout {
    fn calcular(dpi: u32, estado: &EstadoMenu) -> Self {
        let dpi = dpi.clamp(96, 384);
        let f = dpi as f32 / 96.0;
        let esc = |dp: i32| ((dp as f32 * f).round() as i32).max(1);

        let largura = esc(LARGURA_BASE_DP);
        let margem = esc(12);
        let inner_l = largura - 2 * margem;
        let raio = esc(8);
        let gap_ancora = esc(8);

        let mut y = margem;

        // Header: "Desktop Pets" + status pill + telemetry
        let status_l = esc(68);
        let status_a = esc(22);
        let titulo_a = esc(22);
        let titulo_ret = Ret { x: margem, y, l: inner_l - status_l - esc(8), a: titulo_a };
        let status_pill_ret = Ret { x: margem + inner_l - status_l, y, l: status_l, a: status_a };
        y += titulo_a + esc(2);

        let telemetria_a = esc(16);
        let telemetria_ret = Ret { x: margem, y, l: inner_l, a: telemetria_a };
        y += telemetria_a + esc(8);

        // Party ativa (chips P1..P5 + botão "+ Adicionar")
        let party_rotulo_a = esc(16);
        let party_rotulo_ret = Ret { x: margem, y, l: inner_l, a: party_rotulo_a };
        y += party_rotulo_a + esc(4);

        let ativos = &estado.ativos[..estado.ativos.len().min(MAX_PETS)];
        let mostrar_remover = ativos.len() > 1;
        let total_chips = ativos.len() + 1; // +1 para o chip "+ Adicionar"
        let chip_esp = esc(6);
        let chip_l = (inner_l - chip_esp) / 2;
        let chip_a = esc(24);
        let fechar_l = esc(20);

        let mut chips_party = Vec::with_capacity(ativos.len());
        for (i, pet) in ativos.iter().enumerate() {
            let lin = (i / 2) as i32;
            let col = (i % 2) as i32;
            let cx = margem + col * (chip_l + chip_esp);
            let cy = y + lin * (chip_a + chip_esp);
            let ret = Ret { x: cx, y: cy, l: chip_l, a: chip_a };
            let fechar_ret = if mostrar_remover {
                Some(Ret { x: cx + chip_l - fechar_l - esc(2), y: cy + esc(2), l: fechar_l, a: chip_a - esc(4) })
            } else {
                None
            };
            chips_party.push(ChipParty {
                ret,
                fechar_ret,
                uid: pet.uid,
                nome: pet.nome.clone(),
                indice_slot: i,
            });
        }

        let add_idx = ativos.len();
        let add_lin = (add_idx / 2) as i32;
        let add_col = (add_idx % 2) as i32;
        let adicionar_ret = Some(Ret {
            x: margem + add_col * (chip_l + chip_esp),
            y: y + add_lin * (chip_a + chip_esp),
            l: chip_l,
            a: chip_a,
        });

        let linhas_party = ((total_chips + 1) / 2).max(1) as i32;
        y += linhas_party * chip_a + (linhas_party - 1) * chip_esp + esc(8);

        // Controle segmentado de tamanho: P | M | G | XG
        let tamanho_rotulo_a = esc(16);
        let tamanho_rotulo_ret = Ret { x: margem, y, l: inner_l, a: tamanho_rotulo_a };
        y += tamanho_rotulo_a + esc(4);

        let trilha_a = esc(28);
        let tamanho_trilha_ret = Ret { x: margem, y, l: inner_l, a: trilha_a };
        let pad_seg = esc(3);
        let seg_esp = esc(3);
        let seg_l = (inner_l - 2 * pad_seg - 3 * seg_esp) / 4;
        let seg_a = trilha_a - 2 * pad_seg;
        let mut segmentos_escala = [Ret { x: 0, y: 0, l: 0, a: 0 }; 4];
        for (i, seg) in segmentos_escala.iter_mut().enumerate() {
            let sx = margem + pad_seg + i as i32 * (seg_l + seg_esp);
            *seg = Ret { x: sx, y: y + pad_seg, l: seg_l, a: seg_a };
        }
        y += trilha_a + esc(8);

        // Cartão de toggles rápidos
        let toggle_a = esc(28);
        let erro_extra_a = if estado.atalho_erro.is_some() { esc(15) } else { 0 };
        let switch_l = esc(36);
        let switch_a = esc(18);
        let cartao_pad_v = esc(4);
        let toggles_topo = y;

        let mut cur_y = toggles_topo + cartao_pad_v;
        let mut toggles_ret = [Ret { x: 0, y: 0, l: 0, a: 0 }; 7];
        let mut switches_ret = [Ret { x: 0, y: 0, l: 0, a: 0 }; 7];
        let mut atalho_erro_ret = None;

        for i in 0..TOGGLES.len() {
            let linha_a = if i == INDICE_TOGGLE_ATALHO { toggle_a + erro_extra_a } else { toggle_a };
            toggles_ret[i] = Ret { x: margem + esc(2), y: cur_y, l: inner_l - esc(4), a: linha_a };
            switches_ret[i] = Ret {
                x: margem + inner_l - esc(10) - switch_l,
                y: cur_y + (toggle_a - switch_a) / 2,
                l: switch_l,
                a: switch_a,
            };
            if i == INDICE_TOGGLE_ATALHO && erro_extra_a > 0 {
                atalho_erro_ret = Some(Ret {
                    x: margem + esc(10),
                    y: cur_y + toggle_a - esc(4),
                    l: inner_l - esc(20),
                    a: erro_extra_a,
                });
            }
            cur_y += linha_a;
        }
        let toggles_cartao_ret = Ret {
            x: margem,
            y: toggles_topo,
            l: inner_l,
            a: (cur_y - toggles_topo) + cartao_pad_v,
        };
        y = toggles_cartao_ret.y + toggles_cartao_ret.a + esc(8);

        // Rodapé: 2 botões primários + 3 botões utilitários
        let btn_a = esc(28);
        let btn_esp = esc(6);
        let btn2_l = (inner_l - btn_esp) / 2;
        let btn3_l = (inner_l - 2 * btn_esp) / 3;
        let y_row2 = y + btn_a + btn_esp;

        let botoes_rodape = [
            (AcaoRodape::Galeria, Ret { x: margem, y, l: btn2_l, a: btn_a }),
            (AcaoRodape::Comemorar, Ret { x: margem + btn2_l + btn_esp, y, l: inner_l - btn2_l - btn_esp, a: btn_a }),
            (AcaoRodape::Importar, Ret { x: margem, y: y_row2, l: btn3_l, a: btn_a }),
            (AcaoRodape::Pausar, Ret { x: margem + btn3_l + btn_esp, y: y_row2, l: btn3_l, a: btn_a }),
            (
                AcaoRodape::Sair,
                Ret { x: margem + 2 * (btn3_l + btn_esp), y: y_row2, l: inner_l - 2 * (btn3_l + btn_esp), a: btn_a },
            ),
        ];

        let altura = y_row2 + btn_a + margem;

        Self {
            dpi,
            largura,
            altura,
            margem,
            raio,
            gap_ancora,
            titulo_ret,
            status_pill_ret,
            telemetria_ret,
            party_rotulo_ret,
            chips_party,
            adicionar_ret,
            pode_adicionar: estado.pode_adicionar,
            tamanho_rotulo_ret,
            tamanho_trilha_ret,
            segmentos_escala,
            toggles_cartao_ret,
            toggles_ret,
            switches_ret,
            atalho_erro_ret,
            botoes_rodape,
            fonte_titulo_px: esc(16),
            fonte_corpo_px: esc(13),
            fonte_pequena_px: esc(11),
        }
    }

    fn hit_test(&self, px: i32, py: i32) -> Option<AlvoHit> {
        for chip in &self.chips_party {
            if let Some(fr) = chip.fechar_ret {
                if fr.contem(px, py) {
                    return Some(AlvoHit::RemoverPet(chip.uid));
                }
            }
        }
        if self.pode_adicionar {
            if let Some(r) = self.adicionar_ret {
                if r.contem(px, py) {
                    return Some(AlvoHit::AdicionarPet);
                }
            }
        }
        for (i, r) in self.segmentos_escala.iter().enumerate() {
            if r.contem(px, py) {
                return Some(AlvoHit::SegmentoEscala(i));
            }
        }
        for (i, r) in self.toggles_ret.iter().enumerate() {
            if r.contem(px, py) {
                return Some(AlvoHit::Toggle(i));
            }
        }
        for &(acao, r) in &self.botoes_rodape {
            if r.contem(px, py) {
                return Some(AlvoHit::Acao(acao));
            }
        }
        None
    }

    fn comando_de_hit(hit: AlvoHit) -> Comando {
        match hit {
            AlvoHit::RemoverPet(uid) => Comando::RemoverPet(uid),
            AlvoHit::AdicionarPet => Comando::AdicionarPet,
            AlvoHit::SegmentoEscala(i) => {
                let (_, _, escala) = bandeja::ESCALAS_BOTOES[i.min(bandeja::ESCALAS_BOTOES.len() - 1)];
                Comando::Escala(escala)
            }
            AlvoHit::Toggle(i) => TOGGLES[i.min(TOGGLES.len() - 1)].comando,
            AlvoHit::Acao(AcaoRodape::Galeria) => Comando::Galeria,
            AlvoHit::Acao(AcaoRodape::Comemorar) => Comando::CelebrateAll,
            AlvoHit::Acao(AcaoRodape::Importar) => Comando::ImportarPacote,
            AlvoHit::Acao(AcaoRodape::Pausar) => Comando::Pausar,
            AlvoHit::Acao(AcaoRodape::Sair) => Comando::Sair,
        }
    }
}

fn calcular_posicao_flyout(
    ancora: Option<RECT>,
    cursor: POINT,
    largura: i32,
    altura: i32,
    area: &Area,
    gap: i32,
) -> (i32, i32) {
    let (mut x, mut y) = if let Some(r) = ancora {
        let cx = (r.left + r.right) / 2;
        let x0 = cx - largura / 2;
        let acima = r.top - altura - gap;
        let abaixo = r.bottom + gap;
        let y0 = if acima >= area.topo || (r.top + r.bottom) / 2 > (area.topo + area.base) / 2 {
            acima
        } else {
            abaixo
        };
        (x0, y0)
    } else {
        let x0 = cursor.x - largura / 2;
        let acima = cursor.y - altura - gap;
        let y0 = if acima >= area.topo { acima } else { cursor.y + gap };
        (x0, y0)
    };
    let min_x = area.esquerda + gap;
    let max_x = (area.direita - largura - gap).max(area.esquerda);
    let min_y = area.topo + gap;
    let max_y = (area.base - altura - gap).max(area.topo);
    x = x.clamp(min_x, max_x);
    y = y.clamp(min_y, max_y);
    (x, y)
}

unsafe fn obter_ancora_bandeja(owner: HWND) -> Option<RECT> {
    if owner.is_null() {
        return None;
    }
    let ident = NOTIFYICONIDENTIFIER {
        cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: owner,
        uID: ID_ICONE,
        guidItem: std::mem::zeroed(),
    };
    let mut r: RECT = std::mem::zeroed();
    if Shell_NotifyIconGetRect(&ident, &mut r) == 0 && r.right > r.left && r.bottom > r.top {
        Some(r)
    } else {
        None
    }
}

struct SuperficieFlyout {
    dc: HDC,
    bmp: HBITMAP,
    bmp_antigo: HGDIOBJ,
    bits: *mut u8,
    largura: i32,
    altura: i32,
}

impl SuperficieFlyout {
    unsafe fn criar(largura: i32, altura: i32) -> Option<Self> {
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
        Some(Self { dc, bmp, bmp_antigo, bits: bits as *mut u8, largura, altura })
    }
}

impl Drop for SuperficieFlyout {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.bmp_antigo);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

unsafe extern "system" fn enum_fonte_proc(
    _lf: *const LOGFONTW,
    _tm: *const TEXTMETRICW,
    _tipo: u32,
    lp: LPARAM,
) -> i32 {
    if lp != 0 {
        let achou = &mut *(lp as *mut bool);
        *achou = true;
    }
    0
}

unsafe fn fonte_disponivel(nome: &str) -> bool {
    let tela = GetDC(null_mut());
    if tela.is_null() {
        return false;
    }
    let mut lf: LOGFONTW = std::mem::zeroed();
    lf.lfCharSet = DEFAULT_CHARSET;
    let utf16: Vec<u16> = nome.encode_utf16().take(31).collect();
    lf.lfFaceName[..utf16.len()].copy_from_slice(&utf16);
    let mut achou = false;
    EnumFontFamiliesExW(tela, &lf, Some(enum_fonte_proc), &mut achou as *mut bool as LPARAM, 0);
    ReleaseDC(null_mut(), tela);
    achou
}

unsafe fn criar_fonte_flyout(px: i32, peso: i32, nome: &[u16]) -> HFONT {
    CreateFontW(
        -px.max(8),
        0,
        0,
        0,
        peso,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        0,
        0,
        CLEARTYPE_QUALITY as u32,
        0,
        nome.as_ptr(),
    )
}

struct FontesFlyout {
    titulo: HFONT,
    corpo: HFONT,
    corpo_bold: HFONT,
    pequena: HFONT,
}

impl FontesFlyout {
    unsafe fn criar(layout: &LayoutFlyout, nome: &[u16]) -> Self {
        Self {
            titulo: criar_fonte_flyout(layout.fonte_titulo_px, FW_SEMIBOLD as i32, nome),
            corpo: criar_fonte_flyout(layout.fonte_corpo_px, FW_NORMAL as i32, nome),
            corpo_bold: criar_fonte_flyout(layout.fonte_corpo_px, FW_SEMIBOLD as i32, nome),
            pequena: criar_fonte_flyout(layout.fonte_pequena_px, FW_NORMAL as i32, nome),
        }
    }
}

impl Drop for FontesFlyout {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.titulo);
            DeleteObject(self.corpo);
            DeleteObject(self.corpo_bold);
            DeleteObject(self.pequena);
        }
    }
}

struct FlyoutEstado {
    owner: HWND,
    hwnd: HWND,
    visivel: bool,
    escuro: bool,
    nome_fonte: Vec<u16>,
    estado: EstadoMenu,
    layout: LayoutFlyout,
    superficie: Option<SuperficieFlyout>,
    fontes: Option<FontesFlyout>,
    hover: Option<AlvoHit>,
    pressionado: Option<AlvoHit>,
    rastreando_mouse: bool,
    ultimo_fechamento_inativo: Option<Instant>,
}

impl FlyoutEstado {
    fn recriar_recursos_gdi(&mut self) {
        self.superficie = unsafe { SuperficieFlyout::criar(self.layout.largura, self.layout.altura) };
        self.fontes = Some(unsafe { FontesFlyout::criar(&self.layout, &self.nome_fonte) });
    }

    fn aplicar_estado_otimista(&mut self, cmd: Comando) {
        match cmd {
            Comando::SentarJanela => self.estado.sentar_janela = !self.estado.sentar_janela,
            Comando::ModoFoco => self.estado.modo_foco = !self.estado.modo_foco,
            Comando::Fantasma => self.estado.fantasma = !self.estado.fantasma,
            Comando::Cantinho => self.estado.cantinho = !self.estado.cantinho,
            Comando::AtalhoComemorar => {
                self.estado.atalho_comemorar = !self.estado.atalho_comemorar;
                if !self.estado.atalho_comemorar {
                    self.estado.atalho_erro = None;
                }
            }
            Comando::MinimizarBandeja => {
                self.estado.minimizar_para_bandeja = !self.estado.minimizar_para_bandeja;
            }
            Comando::IniciarComWindows => {
                self.estado.iniciar_com_windows = !self.estado.iniciar_com_windows;
            }
            Comando::Escala(e) => self.estado.escala = e,
            Comando::Pausar => self.estado.pausado = !self.estado.pausado,
            Comando::RemoverPet(uid) => {
                if self.estado.ativos.len() > 1 {
                    self.estado.ativos.retain(|p| p.uid != uid);
                    self.estado.pode_adicionar = self.estado.ativos.len() < MAX_PETS;
                }
            }
            Comando::Galeria | Comando::AdicionarPet | Comando::CelebrateAll | Comando::ImportarPacote | Comando::Sair => {}
        }
    }
}

pub struct FlyoutBandeja {
    inner: Box<RefCell<FlyoutEstado>>,
}

impl FlyoutBandeja {
    pub fn novo(owner: HWND) -> Self {
        let estado = EstadoMenu::default();
        let dpi = sistema::dpi_do_monitor_do_cursor();
        let layout = LayoutFlyout::calcular(dpi, &estado);
        let nome = if unsafe { fonte_disponivel("Segoe UI Variable Text") } {
            w("Segoe UI Variable Text")
        } else {
            w("Segoe UI")
        };
        let inner = Box::new(RefCell::new(FlyoutEstado {
            owner,
            hwnd: null_mut(),
            visivel: false,
            escuro: tema::escuro_do_sistema(),
            nome_fonte: nome,
            estado,
            layout,
            superficie: None,
            fontes: None,
            hover: None,
            pressionado: None,
            rastreando_mouse: false,
            ultimo_fechamento_inativo: None,
        }));
        Self { inner }
    }

    pub fn visivel(&self) -> bool {
        self.inner.borrow().visivel
    }

    pub fn alternar(&mut self, estado: &EstadoMenu) {
        let (esta_visivel, suprimir) = {
            let e = self.inner.borrow();
            (
                e.visivel,
                deve_suprimir_reabertura(e.ultimo_fechamento_inativo, Instant::now()),
            )
        };
        if esta_visivel {
            self.fechar();
        } else if suprimir {
            if let Ok(mut e) = self.inner.try_borrow_mut() {
                e.ultimo_fechamento_inativo = None;
            }
        } else {
            self.abrir(estado);
        }
    }

    pub fn abrir(&mut self, estado: &EstadoMenu) {
        let (hwnd, owner) = {
            let mut e = self.inner.borrow_mut();
            e.ultimo_fechamento_inativo = None;
            e.estado = estado.clone();
            e.escuro = tema::escuro_do_sistema();
            e.hover = None;
            e.pressionado = None;
            (e.hwnd, e.owner)
        };

        let hwnd = if hwnd.is_null() {
            let novo_hwnd = unsafe { criar_janela_flyout(owner, &*self.inner as *const RefCell<FlyoutEstado>) };
            if novo_hwnd.is_null() {
                return;
            }
            {
                let mut e = self.inner.borrow_mut();
                e.hwnd = novo_hwnd;
            }
            novo_hwnd
        } else {
            hwnd
        };

        let dpi = sistema::dpi_do_monitor_do_cursor();
        let (largura, altura, gap, escuro) = {
            let mut e = self.inner.borrow_mut();
            e.layout = LayoutFlyout::calcular(dpi, &e.estado);
            e.recriar_recursos_gdi();
            e.visivel = true;
            (e.layout.largura, e.layout.altura, e.layout.gap_ancora, e.escuro)
        };

        unsafe {
            aplicar_dwm(hwnd, escuro);
            let ancora = obter_ancora_bandeja(owner);
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let area = sistema::area_trabalho_do_cursor();
            let (win_l, win_a) = ajustar_tamanho_janela(hwnd, largura, altura, dpi);
            let (x, y) = calcular_posicao_flyout(ancora, pt, win_l, win_a, &area, gap);
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, win_l, win_a, SWP_SHOWWINDOW);
            SetForegroundWindow(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
    }

    pub fn fechar(&mut self) {
        let hwnd = {
            let mut e = self.inner.borrow_mut();
            e.visivel = false;
            e.hover = None;
            e.pressionado = None;
            e.rastreando_mouse = false;
            e.hwnd
        };
        if !hwnd.is_null() {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }

    pub fn atualizar(&mut self, estado: &EstadoMenu) {
        let (hwnd, visivel, precisa_redimensionar, largura, altura, dpi) = {
            let mut e = self.inner.borrow_mut();
            e.estado = estado.clone();
            if !e.visivel || e.hwnd.is_null() {
                return;
            }
            let dpi = e.layout.dpi;
            let novo_layout = LayoutFlyout::calcular(dpi, &e.estado);
            let mudou_tam = novo_layout.largura != e.layout.largura || novo_layout.altura != e.layout.altura;
            e.layout = novo_layout;
            if mudou_tam || e.superficie.is_none() {
                e.recriar_recursos_gdi();
            }
            (e.hwnd, e.visivel, mudou_tam, e.layout.largura, e.layout.altura, dpi)
        };
        if visivel && !hwnd.is_null() {
            unsafe {
                if precisa_redimensionar {
                    let (win_l, win_a) = ajustar_tamanho_janela(hwnd, largura, altura, dpi);
                    let mut r: RECT = std::mem::zeroed();
                    if GetWindowRect(hwnd, &mut r) != 0 {
                        let dy = (r.bottom - r.top) - win_a;
                        SetWindowPos(hwnd, null_mut(), r.left, r.top + dy, win_l, win_a, SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                }
                InvalidateRect(hwnd, null(), 0);
            }
        }
    }

    pub fn recarregar_tema(&mut self) {
        let (hwnd, escuro, visivel) = {
            let mut e = self.inner.borrow_mut();
            e.escuro = tema::escuro_do_sistema();
            (e.hwnd, e.escuro, e.visivel)
        };
        if !hwnd.is_null() {
            unsafe {
                aplicar_dwm(hwnd, escuro);
                if visivel {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
        }
    }
}

impl Drop for FlyoutBandeja {
    fn drop(&mut self) {
        let hwnd = {
            let mut e = self.inner.borrow_mut();
            e.visivel = false;
            std::mem::replace(&mut e.hwnd, null_mut())
        };
        if !hwnd.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DestroyWindow(hwnd);
            }
        }
    }
}

unsafe fn ajustar_tamanho_janela(hwnd: HWND, cliente_l: i32, cliente_a: i32, dpi: u32) -> (i32, i32) {
    let estilo = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let mut r = RECT { left: 0, top: 0, right: cliente_l, bottom: cliente_a };
    AdjustWindowRectExForDpi(&mut r, estilo, 0, ex, dpi);
    (r.right - r.left, r.bottom - r.top)
}

unsafe fn aplicar_dwm(hwnd: HWND, escuro: bool) {
    let canto = DWMWCP_ROUND;
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE as u32,
        &canto as *const i32 as *const c_void,
        4,
    );
    let dark_val = escuro as i32;
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
        &dark_val as *const i32 as *const c_void,
        4,
    );
    let borda = colorref(paleta(escuro).borda);
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR as u32,
        &borda as *const u32 as *const c_void,
        4,
    );
}

unsafe fn criar_janela_flyout(owner: HWND, estado_ptr: *const RefCell<FlyoutEstado>) -> HWND {
    let inst = GetModuleHandleW(null());
    let classe = w("DesktopPetsFlyout");
    CLASSE_FLYOUT.call_once(|| {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc_flyout),
            hInstance: inst,
            lpszClassName: classe.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            ..std::mem::zeroed()
        };
        if RegisterClassExW(&wc) != 0 || windows_sys::Win32::Foundation::GetLastError() == 1410 {
            CLASSE_FLYOUT_OK.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    if !CLASSE_FLYOUT_OK.load(std::sync::atomic::Ordering::Relaxed) {
        return null_mut();
    }
    let titulo = w("Desktop Pets");
    let hwnd = CreateWindowExW(
        JANELA_FLYOUT_EX,
        classe.as_ptr(),
        titulo.as_ptr(),
        JANELA_FLYOUT_ESTILO,
        0,
        0,
        320,
        400,
        owner,
        null_mut(),
        inst,
        null(),
    );
    if !hwnd.is_null() {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, estado_ptr as isize);
    }
    hwnd
}

unsafe fn com_estado<R>(hwnd: HWND, f: impl FnOnce(&mut FlyoutEstado) -> R) -> Option<R> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<FlyoutEstado>;
    if ptr.is_null() {
        return None;
    }
    let cell = &*ptr;
    let Ok(mut guard) = cell.try_borrow_mut() else {
        return None;
    };
    Some(f(&mut guard))
}

unsafe extern "system" fn wndproc_flyout(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp & 0xFFFF) as i16 as i32, ((lp >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_ACTIVATE => {
            if (wp & 0xFFFF) as u32 == WA_INACTIVE {
                let ocultar = com_estado(hwnd, |e| {
                    let estava = e.visivel;
                    e.visivel = false;
                    e.hover = None;
                    e.pressionado = None;
                    e.rastreando_mouse = false;
                    e.ultimo_fechamento_inativo = Some(Instant::now());
                    estava
                })
                .unwrap_or(false);
                if ocultar {
                    ShowWindow(hwnd, SW_HIDE);
                }
            }
            0
        }
        WM_KEYDOWN if wp == VK_ESCAPE as usize => {
            let ocultar = com_estado(hwnd, |e| {
                e.visivel = false;
                e.hover = None;
                e.pressionado = None;
                e.rastreando_mouse = false;
                true
            })
            .unwrap_or(false);
            if ocultar {
                ShowWindow(hwnd, SW_HIDE);
            }
            0
        }
        WM_MOUSEMOVE => {
            let (mudou, iniciar_rastreio) = com_estado(hwnd, |e| {
                let novo = e.layout.hit_test(x, y);
                let mudou = std::mem::replace(&mut e.hover, novo) != novo;
                let iniciar = !e.rastreando_mouse;
                if iniciar {
                    e.rastreando_mouse = true;
                }
                (mudou, iniciar)
            })
            .unwrap_or((false, false));
            if iniciar_rastreio {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut tme);
            }
            if mudou {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mudou = com_estado(hwnd, |e| {
                e.rastreando_mouse = false;
                let m = e.hover.take().is_some();
                e.pressionado = None;
                m
            })
            .unwrap_or(false);
            if mudou {
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN => {
            com_estado(hwnd, |e| {
                e.pressionado = e.layout.hit_test(x, y);
            });
            0
        }
        WM_LBUTTONUP => {
            let resultado = com_estado(hwnd, |e| {
                let inicio = e.pressionado.take();
                let fim = e.layout.hit_test(x, y);
                match (inicio, fim) {
                    (Some(a), Some(b)) if a == b => {
                        let cmd = LayoutFlyout::comando_de_hit(a);
                        let fechar = comando_fecha_flyout(cmd);
                        if fechar {
                            e.visivel = false;
                            e.hover = None;
                            e.rastreando_mouse = false;
                            Some((cmd, true, false, 0, 0, 0))
                        } else {
                            e.aplicar_estado_otimista(cmd);
                            let dpi = e.layout.dpi;
                            let novo_layout = LayoutFlyout::calcular(dpi, &e.estado);
                            let mudou_tam = novo_layout.largura != e.layout.largura || novo_layout.altura != e.layout.altura;
                            e.layout = novo_layout;
                            if mudou_tam {
                                e.recriar_recursos_gdi();
                            }
                            Some((cmd, false, mudou_tam, e.layout.largura, e.layout.altura, dpi))
                        }
                    }
                    _ => None,
                }
            })
            .flatten();

            if let Some((cmd, fechar, mudou_tam, largura, altura, dpi)) = resultado {
                janela::registrar_evento_externo(EventoEntrada::ComandoBandeja(cmd));
                if fechar {
                    ShowWindow(hwnd, SW_HIDE);
                } else {
                    if mudou_tam {
                        let (win_l, win_a) = ajustar_tamanho_janela(hwnd, largura, altura, dpi);
                        let mut r: RECT = std::mem::zeroed();
                        if GetWindowRect(hwnd, &mut r) != 0 {
                            let dy = (r.bottom - r.top) - win_a;
                            SetWindowPos(hwnd, null_mut(), r.left, r.top + dy, win_l, win_a, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_SETCURSOR
            if (lp & 0xFFFF) as u32 == HTCLIENT
                && com_estado(hwnd, |e| e.hover.is_some()) == Some(true) =>
        {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            1
        }
        WM_DPICHANGED => {
            let novo_dpi = (wp & 0xFFFF) as u32;
            let info = com_estado(hwnd, |e| {
                let novo_dpi = novo_dpi.clamp(96, 384);
                if novo_dpi == e.layout.dpi {
                    return None;
                }
                e.layout = LayoutFlyout::calcular(novo_dpi, &e.estado);
                e.recriar_recursos_gdi();
                Some((e.layout.largura, e.layout.altura, novo_dpi))
            })
            .flatten();
            if let Some((l, a, dpi)) = info {
                let (win_l, win_a) = ajustar_tamanho_janela(hwnd, l, a, dpi);
                if lp != 0 {
                    let sug = &*(lp as *const RECT);
                    SetWindowPos(hwnd, null_mut(), sug.left, sug.top, win_l, win_a, SWP_NOZORDER | SWP_NOACTIVATE);
                } else {
                    SetWindowPos(hwnd, null_mut(), 0, 0, win_l, win_a, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_SETTINGCHANGE => {
            let escuro = tema::escuro_do_sistema();
            let atualizar = com_estado(hwnd, |e| {
                if e.escuro != escuro {
                    e.escuro = escuro;
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
            if atualizar {
                aplicar_dwm(hwnd, escuro);
                InvalidateRect(hwnd, null(), 0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            pintar_flyout(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn pintar_flyout(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc_janela = BeginPaint(hwnd, &mut ps);
    com_estado(hwnd, |e| {
        if e.superficie.is_none() || e.fontes.is_none() {
            e.recriar_recursos_gdi();
        }
        let (Some(sup), Some(fontes)) = (&e.superficie, &e.fontes) else {
            return;
        };
        let (largura, altura) = (sup.largura, sup.altura);
        let px = std::slice::from_raw_parts_mut(sup.bits, (largura * altura * 4) as usize);
        GdiFlush();
        desenhar_fundo_e_controles(px, largura, altura, &e.layout, &e.estado, e.escuro, e.hover);
        GdiFlush();
        escrever_textos(sup.dc, fontes, &e.layout, &e.estado, e.escuro, e.hover);
        let r = ps.rcPaint;
        let (x, y) = (r.left.max(0), r.top.max(0));
        let (w, h) = (r.right.min(largura) - x, r.bottom.min(altura) - y);
        if w > 0 && h > 0 {
            BitBlt(dc_janela, x, y, w, h, sup.dc, x, y, SRCCOPY);
        }
    });
    EndPaint(hwnd, &ps);
}

fn misturar_pixel(px: &mut [u8], largura: i32, x: i32, y: i32, cor: [u8; 3], cov: f32) {
    let o = ((y * largura + x) * 4) as usize;
    let a = cov.clamp(0.0, 1.0);
    if a >= 0.996 {
        px[o] = cor[2];
        px[o + 1] = cor[1];
        px[o + 2] = cor[0];
        px[o + 3] = 255;
        return;
    }
    if a <= 0.004 {
        return;
    }
    let inv = 1.0 - a;
    px[o] = (cor[2] as f32 * a + px[o] as f32 * inv).round() as u8;
    px[o + 1] = (cor[1] as f32 * a + px[o + 1] as f32 * inv).round() as u8;
    px[o + 2] = (cor[0] as f32 * a + px[o + 2] as f32 * inv).round() as u8;
    px[o + 3] = 255;
}

fn preencher_solido(px: &mut [u8], largura: i32, altura: i32, cor: [u8; 3]) {
    let bgrx = u32::from_le_bytes([cor[2], cor[1], cor[0], 255]);
    let n = (largura * altura) as usize;
    for chunk in px[..n * 4].chunks_exact_mut(4) {
        chunk.copy_from_slice(&bgrx.to_le_bytes());
    }
}

fn desenhar_arredondado(
    px: &mut [u8],
    largura: i32,
    altura: i32,
    ret: Ret,
    raio: f32,
    fundo: [u8; 3],
    borda: Option<[u8; 3]>,
) {
    if ret.l <= 0 || ret.a <= 0 {
        return;
    }
    let r = raio.min(ret.l as f32 * 0.5).min(ret.a as f32 * 0.5).max(0.0);
    let x0 = ret.x.max(0);
    let y0 = ret.y.max(0);
    let x1 = (ret.x + ret.l).min(largura);
    let y1 = (ret.y + ret.a).min(altura);
    let cx = ret.x as f32 + ret.l as f32 * 0.5;
    let cy = ret.y as f32 + ret.a as f32 * 0.5;
    let hx = ret.l as f32 * 0.5 - r;
    let hy = ret.a as f32 * 0.5 - r;
    let bgrx = u32::from_le_bytes([fundo[2], fundo[1], fundo[0], 255]).to_le_bytes();

    for yy in y0..y1 {
        let dy = (yy as f32 + 0.5 - cy).abs() - hy;
        let row_off = (yy * largura) as usize;
        for xx in x0..x1 {
            let dx = (xx as f32 + 0.5 - cx).abs() - hx;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
            if dist <= -1.0 {
                let o = (row_off + xx as usize) * 4;
                px[o..o + 4].copy_from_slice(&bgrx);
            } else if dist < 0.75 {
                let cov_fora = (0.5 - dist).clamp(0.0, 1.0);
                if let Some(cor_borda) = borda {
                    if dist >= -1.25 {
                        let peso_borda = ((dist + 1.25) / 1.0).clamp(0.0, 1.0);
                        let cor_mix = [
                            (cor_borda[0] as f32 * peso_borda + fundo[0] as f32 * (1.0 - peso_borda)).round() as u8,
                            (cor_borda[1] as f32 * peso_borda + fundo[1] as f32 * (1.0 - peso_borda)).round() as u8,
                            (cor_borda[2] as f32 * peso_borda + fundo[2] as f32 * (1.0 - peso_borda)).round() as u8,
                        ];
                        misturar_pixel(px, largura, xx, yy, cor_mix, cov_fora);
                    } else {
                        misturar_pixel(px, largura, xx, yy, fundo, cov_fora);
                    }
                } else {
                    misturar_pixel(px, largura, xx, yy, fundo, cov_fora);
                }
            }
        }
    }
}

fn desenhar_divisor_h(px: &mut [u8], largura: i32, altura: i32, x0: i32, x1: i32, y: i32, cor: [u8; 3], cov: f32) {
    if y < 0 || y >= altura {
        return;
    }
    let xa = x0.max(0);
    let xb = x1.min(largura);
    for xx in xa..xb {
        misturar_pixel(px, largura, xx, y, cor, cov);
    }
}

fn desenhar_circulo(px: &mut [u8], largura: i32, altura: i32, cx: f32, cy: f32, raio: f32, cor: [u8; 3]) {
    let x0 = (cx - raio - 1.0).floor().max(0.0) as i32;
    let y0 = (cy - raio - 1.0).floor().max(0.0) as i32;
    let x1 = (cx + raio + 1.0).ceil().min(largura as f32) as i32;
    let y1 = (cy + raio + 1.0).ceil().min(altura as f32) as i32;
    for yy in y0..y1 {
        for xx in x0..x1 {
            let d = (xx as f32 + 0.5 - cx).hypot(yy as f32 + 0.5 - cy) - raio;
            if d < 0.75 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                misturar_pixel(px, largura, xx, yy, cor, cov);
            }
        }
    }
}

fn desenhar_fundo_e_controles(
    px: &mut [u8],
    largura: i32,
    altura: i32,
    layout: &LayoutFlyout,
    estado: &EstadoMenu,
    escuro: bool,
    hover: Option<AlvoHit>,
) {
    let p = paleta(escuro);
    let raio = layout.raio as f32;
    preencher_solido(px, largura, altura, p.fundo);

    // Pílula de status no cabeçalho
    let (st_fundo, _) = if estado.pausado {
        (p.status_pausado_fundo, p.status_pausado_texto)
    } else {
        (p.status_ativo_fundo, p.status_ativo_texto)
    };
    desenhar_arredondado(px, largura, altura, layout.status_pill_ret, layout.status_pill_ret.a as f32 * 0.5, st_fundo, None);

    // Chips da party ativa
    for chip in &layout.chips_party {
        let sob_fechar = hover == Some(AlvoHit::RemoverPet(chip.uid));
        desenhar_arredondado(px, largura, altura, chip.ret, raio * 0.75, p.cartao, Some(p.borda));
        if let Some(fr) = chip.fechar_ret {
            if sob_fechar {
                desenhar_arredondado(px, largura, altura, fr, raio * 0.5, p.perigo_hover, None);
            }
        }
    }
    if let Some(add_ret) = layout.adicionar_ret {
        let fundo_add = if !layout.pode_adicionar {
            p.trilha
        } else if hover == Some(AlvoHit::AdicionarPet) {
            p.cartao_hover
        } else {
            p.cartao
        };
        desenhar_arredondado(px, largura, altura, add_ret, raio * 0.75, fundo_add, Some(p.borda));
    }

    // Controle segmentado de tamanho P | M | G | XG
    desenhar_arredondado(px, largura, altura, layout.tamanho_trilha_ret, raio, p.trilha, Some(p.borda));
    let escala_idx = bandeja::indice_escala_mais_proxima(estado.escala);
    for (i, &seg) in layout.segmentos_escala.iter().enumerate() {
        let ativo = i == escala_idx;
        let sob = hover == Some(AlvoHit::SegmentoEscala(i));
        if ativo {
            desenhar_arredondado(px, largura, altura, seg, raio * 0.7, p.destaque, None);
        } else if sob {
            desenhar_arredondado(px, largura, altura, seg, raio * 0.7, p.cartao_hover, None);
        }
    }

    // Cartão de toggles rápidos + pílulas de switch + divisórias sutis estilo Win11
    desenhar_arredondado(px, largura, altura, layout.toggles_cartao_ret, raio, p.cartao, Some(p.borda));
    let div_pad = (layout.margem * 3 / 4).max(6);
    let div_x0 = layout.toggles_cartao_ret.x + div_pad;
    let div_x1 = layout.toggles_cartao_ret.x + layout.toggles_cartao_ret.l - div_pad;
    for (i, &linha) in layout.toggles_ret.iter().enumerate() {
        let eh_hover = hover == Some(AlvoHit::Toggle(i));
        if eh_hover {
            desenhar_arredondado(px, largura, altura, linha, raio * 0.7, p.cartao_hover, None);
        }
        if i + 1 < layout.toggles_ret.len() && !eh_hover && hover != Some(AlvoHit::Toggle(i + 1)) {
            desenhar_divisor_h(px, largura, altura, div_x0, div_x1, linha.y + linha.a - 1, p.borda, 0.35);
        }
        let sw = layout.switches_ret[i];
        let ligado = valor_toggle(estado, i);
        let (trilha_cor, trilha_borda) = if ligado {
            (p.destaque, None)
        } else {
            (p.toggle_off, Some(p.toggle_borda_off))
        };
        desenhar_arredondado(px, largura, altura, sw, sw.a as f32 * 0.5, trilha_cor, trilha_borda);
        let pad_knob = (sw.a as f32 * 0.18).max(2.0);
        let r_knob = sw.a as f32 * 0.5 - pad_knob;
        let cx = if ligado {
            sw.x as f32 + sw.l as f32 - pad_knob - r_knob
        } else {
            sw.x as f32 + pad_knob + r_knob
        };
        let cy = sw.y as f32 + sw.a as f32 * 0.5;
        desenhar_circulo(px, largura, altura, cx, cy, r_knob, p.knob);
    }

    // Botões do rodapé
    for &(acao, ret) in &layout.botoes_rodape {
        let sob = hover == Some(AlvoHit::Acao(acao));
        let (fundo_btn, borda_btn) = match acao {
            AcaoRodape::Galeria => (if sob { p.destaque_hover } else { p.destaque }, None),
            AcaoRodape::Pausar if estado.pausado => (if sob { p.destaque_hover } else { p.destaque }, None),
            AcaoRodape::Sair => (if sob { p.perigo_hover } else { p.perigo_fundo }, Some(p.borda)),
            _ => (if sob { p.cartao_hover } else { p.cartao }, Some(p.borda)),
        };
        desenhar_arredondado(px, largura, altura, ret, raio * 0.75, fundo_btn, borda_btn);
    }
}

unsafe fn escrever_texto_rect(dc: HDC, fonte: HFONT, texto: &str, ret: Ret, cor: [u8; 3], flags: u32) {
    SelectObject(dc, fonte as HGDIOBJ);
    SetTextColor(dc, colorref(cor));
    let mut r = ret.para_rect();
    let utf16 = w(texto);
    DrawTextW(dc, utf16.as_ptr(), (utf16.len().saturating_sub(1)) as i32, &mut r, flags | DT_NOPREFIX);
}

unsafe fn escrever_textos(
    dc: HDC,
    fontes: &FontesFlyout,
    layout: &LayoutFlyout,
    estado: &EstadoMenu,
    escuro: bool,
    hover: Option<AlvoHit>,
) {
    let p = paleta(escuro);
    SetBkMode(dc, TRANSPARENT as i32);

    // Cabeçalho
    escrever_texto_rect(dc, fontes.titulo, "Desktop Pets", layout.titulo_ret, p.texto, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let (st_txt, st_cor) = if estado.pausado {
        ("Pausado", p.status_pausado_texto)
    } else {
        ("Ativo", p.status_ativo_texto)
    };
    escrever_texto_rect(dc, fontes.pequena, st_txt, layout.status_pill_ret, st_cor, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    let telemetria = if estado.resumo_telemetria.trim().is_empty() {
        "Pronto"
    } else {
        estado.resumo_telemetria.as_str()
    };
    escrever_texto_rect(
        dc,
        fontes.pequena,
        telemetria,
        layout.telemetria_ret,
        p.texto_fraco,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    // Party ativa
    let titulo_party = format!("Ativos ({}/{MAX_PETS})", layout.chips_party.len());
    escrever_texto_rect(dc, fontes.pequena, &titulo_party, layout.party_rotulo_ret, p.texto_fraco, DT_LEFT | DT_VCENTER | DT_SINGLELINE);

    let pad_chip = (layout.margem / 2).max(4);
    for chip in &layout.chips_party {
        let texto_l = match chip.fechar_ret {
            Some(fr) => (fr.x - chip.ret.x - pad_chip).max(12),
            None => (chip.ret.l - 2 * pad_chip).max(12),
        };
        let r_nome = Ret { x: chip.ret.x + pad_chip, y: chip.ret.y, l: texto_l, a: chip.ret.a };
        let label = format!("P{} {}", chip.indice_slot + 1, chip.nome);
        escrever_texto_rect(dc, fontes.pequena, &label, r_nome, p.texto, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        if let Some(fr) = chip.fechar_ret {
            let cor_x = if hover == Some(AlvoHit::RemoverPet(chip.uid)) { p.perigo_texto } else { p.texto_fraco };
            escrever_texto_rect(dc, fontes.corpo_bold, "×", fr, cor_x, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }
    if let Some(add_ret) = layout.adicionar_ret {
        let (txt_add, cor_add) = if layout.pode_adicionar {
            ("+ Adicionar", p.texto)
        } else {
            ("Máximo (5/5)", p.texto_fraco)
        };
        escrever_texto_rect(dc, fontes.pequena, txt_add, add_ret, cor_add, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    // Segmentos de tamanho
    escrever_texto_rect(dc, fontes.pequena, "Tamanho", layout.tamanho_rotulo_ret, p.texto_fraco, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let escala_idx = bandeja::indice_escala_mais_proxima(estado.escala);
    for (i, &seg) in layout.segmentos_escala.iter().enumerate() {
        let (sigla, _, _) = bandeja::ESCALAS_BOTOES[i];
        let cor = if i == escala_idx { p.destaque_texto } else { p.texto };
        let fonte = if i == escala_idx { fontes.corpo_bold } else { fontes.corpo };
        escrever_texto_rect(dc, fonte, sigla, seg, cor, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }

    // Toggles
    let pad_tog = (layout.margem / 2).max(6);
    for (i, item) in TOGGLES.iter().enumerate() {
        let r_row = layout.toggles_ret[i];
        let r_sw = layout.switches_ret[i];
        let r_txt = Ret {
            x: r_row.x + pad_tog,
            y: r_row.y,
            l: (r_sw.x - r_row.x - pad_tog - 6).max(20),
            a: layout.toggles_ret[0].a,
        };
        escrever_texto_rect(dc, fontes.corpo, item.rotulo, r_txt, p.texto, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    if let (Some(err), Some(r_err)) = (estado.atalho_erro, layout.atalho_erro_ret) {
        let msg = format!("Atalho ocupado (cód. {err})");
        escrever_texto_rect(dc, fontes.pequena, &msg, r_err, p.erro_texto, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    // Rodapé
    for &(acao, ret) in &layout.botoes_rodape {
        let (rotulo, fonte, cor) = match acao {
            AcaoRodape::Galeria => (
                if estado.galeria_minimizada { "Restaurar galeria" } else { "Galeria…" },
                fontes.corpo_bold,
                p.destaque_texto,
            ),
            AcaoRodape::Comemorar => ("Comemorar!", fontes.corpo, p.texto),
            AcaoRodape::Importar => ("Importar…", fontes.pequena, p.texto),
            AcaoRodape::Pausar => (
                if estado.pausado { "Retomar" } else { "Pausar" },
                if estado.pausado { fontes.corpo_bold } else { fontes.pequena },
                if estado.pausado { p.destaque_texto } else { p.texto },
            ),
            AcaoRodape::Sair => ("Sair", fontes.pequena, p.perigo_texto),
        };
        escrever_texto_rect(dc, fonte, rotulo, ret, cor, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::bandeja::PetAtivoMenu;
    use crate::config::{ESCALA_G, ESCALA_M, ESCALA_MAX_HD, ESCALA_P};

    fn estado_exemplo(qtd_pets: usize) -> EstadoMenu {
        let ativos = (0..qtd_pets)
            .map(|i| PetAtivoMenu { uid: 100 + i, nome: format!("Pet{}", i + 1) })
            .collect::<Vec<_>>();
        EstadoMenu {
            ativos,
            pode_adicionar: qtd_pets < MAX_PETS,
            resumo_telemetria: "2 pets · 12.4 MB · 0.2% CPU".into(),
            ..EstadoMenu::default()
        }
    }

    fn luminancia_relativa(rgb: [u8; 3]) -> f32 {
        let canal = |c: u8| {
            let s = c as f32 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * canal(rgb[0]) + 0.7152 * canal(rgb[1]) + 0.0722 * canal(rgb[2])
    }

    fn contraste_wcag(a: [u8; 3], b: [u8; 3]) -> f32 {
        let la = luminancia_relativa(a);
        let lb = luminancia_relativa(b);
        let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn layout_mantem_320dp_a_96dpi_e_escala_no_hidpi() {
        let est1 = estado_exemplo(1);
        let l96 = LayoutFlyout::calcular(96, &est1);
        assert_eq!(l96.largura, 320);
        assert!(l96.altura > 380 && l96.altura < 520, "altura inesperada em 96 DPI: {}", l96.altura);
        assert!(l96.chips_party[0].fechar_ret.is_none(), "com 1 pet não pode haver botão ×");

        let est5 = estado_exemplo(5);
        let l96_5 = LayoutFlyout::calcular(96, &est5);
        assert!(l96_5.altura > l96.altura, "5 pets deve expandir altura para múltiplas linhas de chips");
        assert!(l96_5.chips_party.iter().all(|c| c.fechar_ret.is_some()));

        let l192 = LayoutFlyout::calcular(192, &est1);
        assert_eq!(l192.largura, 640);
        assert!(l192.altura >= l96.altura * 2 - 4);
    }

    #[test]
    fn layout_adiciona_espaco_de_conflito_quando_atalho_erro_presente() {
        let mut est = estado_exemplo(1);
        let sem_erro = LayoutFlyout::calcular(96, &est);
        assert!(sem_erro.atalho_erro_ret.is_none());
        est.atalho_erro = Some(1409);
        let com_erro = LayoutFlyout::calcular(96, &est);
        assert!(com_erro.atalho_erro_ret.is_some());
        assert!(com_erro.altura > sem_erro.altura);
    }

    #[test]
    fn hit_test_cobre_party_segmentos_toggles_e_rodape() {
        let est = estado_exemplo(2);
        let layout = LayoutFlyout::calcular(96, &est);

        // Botão × do P2
        let fr = layout.chips_party[1].fechar_ret.unwrap();
        let hit_rem = layout.hit_test(fr.x + fr.l / 2, fr.y + fr.a / 2);
        assert_eq!(hit_rem, Some(AlvoHit::RemoverPet(101)));
        assert_eq!(LayoutFlyout::comando_de_hit(hit_rem.unwrap()), Comando::RemoverPet(101));

        // + Adicionar
        let add = layout.adicionar_ret.unwrap();
        let hit_add = layout.hit_test(add.x + add.l / 2, add.y + add.a / 2);
        assert_eq!(hit_add, Some(AlvoHit::AdicionarPet));

        // Quando pode_adicionar = false, hit_test não aciona AdicionarPet
        let mut est_cheio = estado_exemplo(5);
        est_cheio.pode_adicionar = false;
        let layout_cheio = LayoutFlyout::calcular(96, &est_cheio);
        let add_cheio = layout_cheio.adicionar_ret.unwrap();
        assert_eq!(layout_cheio.hit_test(add_cheio.x + add_cheio.l / 2, add_cheio.y + add_cheio.a / 2), None);

        // Segmentos P | M | G | XG
        let esperadas = [ESCALA_P, ESCALA_M, ESCALA_G, ESCALA_MAX_HD];
        for (i, &r) in layout.segmentos_escala.iter().enumerate() {
            let hit = layout.hit_test(r.x + r.l / 2, r.y + r.a / 2).unwrap();
            assert_eq!(hit, AlvoHit::SegmentoEscala(i));
            assert_eq!(LayoutFlyout::comando_de_hit(hit), Comando::Escala(esperadas[i]));
        }

        // Todos os 7 toggles
        let cmds_toggles = [
            Comando::SentarJanela,
            Comando::ModoFoco,
            Comando::Fantasma,
            Comando::Cantinho,
            Comando::AtalhoComemorar,
            Comando::MinimizarBandeja,
            Comando::IniciarComWindows,
        ];
        for (i, &r) in layout.toggles_ret.iter().enumerate() {
            let hit = layout.hit_test(r.x + r.l / 2, r.y + r.a / 2).unwrap();
            assert_eq!(hit, AlvoHit::Toggle(i));
            assert_eq!(LayoutFlyout::comando_de_hit(hit), cmds_toggles[i]);
        }

        // Rodapé
        for &(acao, r) in &layout.botoes_rodape {
            let hit = layout.hit_test(r.x + r.l / 2, r.y + r.a / 2).unwrap();
            assert_eq!(hit, AlvoHit::Acao(acao));
        }
    }

    #[test]
    fn regra_de_persistencia_mantem_flyout_aberto_em_toggles_escala_party_e_pausar() {
        assert!(!comando_fecha_flyout(Comando::SentarJanela));
        assert!(!comando_fecha_flyout(Comando::ModoFoco));
        assert!(!comando_fecha_flyout(Comando::Fantasma));
        assert!(!comando_fecha_flyout(Comando::Cantinho));
        assert!(!comando_fecha_flyout(Comando::AtalhoComemorar));
        assert!(!comando_fecha_flyout(Comando::MinimizarBandeja));
        assert!(!comando_fecha_flyout(Comando::IniciarComWindows));
        assert!(!comando_fecha_flyout(Comando::Escala(ESCALA_G)));
        assert!(!comando_fecha_flyout(Comando::RemoverPet(1)));
        assert!(!comando_fecha_flyout(Comando::Pausar));
        assert!(!comando_fecha_flyout(Comando::CelebrateAll));

        assert!(comando_fecha_flyout(Comando::Galeria));
        assert!(comando_fecha_flyout(Comando::AdicionarPet));
        assert!(comando_fecha_flyout(Comando::ImportarPacote));
        assert!(comando_fecha_flyout(Comando::Sair));
    }

    #[test]
    fn guarda_anti_reabertura_de_200ms_suprime_clique_imediato_e_libera_depois() {
        let t0 = Instant::now();
        assert!(!deve_suprimir_reabertura(None, t0));
        assert!(deve_suprimir_reabertura(Some(t0), t0 + Duration::from_millis(50)));
        assert!(deve_suprimir_reabertura(Some(t0), t0 + Duration::from_millis(199)));
        assert!(!deve_suprimir_reabertura(Some(t0), t0 + Duration::from_millis(200)));
    }

    #[test]
    fn ancoragem_posiciona_acima_da_barra_inferior_e_respeita_limites_da_area() {
        let area = Area { esquerda: 0, topo: 0, direita: 1920, base: 1032 };
        let ancora = RECT { left: 1700, top: 1036, right: 1732, bottom: 1076 };
        let (x, y) = calcular_posicao_flyout(Some(ancora), POINT { x: 1716, y: 1050 }, 320, 440, &area, 8);
        assert_eq!(x, 1556);
        assert_eq!(y, 584);

        // Quando ancorado na borda direita, deve clapar dentro da área útil
        let ancora_borda = RECT { left: 1880, top: 1036, right: 1912, bottom: 1076 };
        let (xb, yb) = calcular_posicao_flyout(Some(ancora_borda), POINT { x: 1896, y: 1050 }, 320, 440, &area, 8);
        assert!(xb + 320 <= area.direita - 8);
        assert!(yb >= area.topo + 8 && yb + 440 <= area.base - 8);

        // Barra no topo -> abre abaixo da âncora
        let area_topo = Area { esquerda: 0, topo: 48, direita: 1920, base: 1080 };
        let ancora_topo = RECT { left: 1600, top: 4, right: 1632, bottom: 44 };
        let (_, yt) = calcular_posicao_flyout(Some(ancora_topo), POINT { x: 1616, y: 20 }, 320, 440, &area_topo, 8);
        assert_eq!(yt, 56);
    }

    #[test]
    fn paletas_escura_e_clara_atendem_contraste_wcag_aa() {
        for (nome, p) in [("escura", &PALETA_ESCURA), ("clara", &PALETA_CLARA)] {
            assert!(contraste_wcag(p.texto, p.fundo) >= 4.5, "{nome}: texto/fundo");
            assert!(contraste_wcag(p.texto, p.cartao) >= 4.5, "{nome}: texto/cartao");
            assert!(contraste_wcag(p.texto_fraco, p.fundo) >= 4.5, "{nome}: texto_fraco/fundo");
            assert!(contraste_wcag(p.texto_fraco, p.cartao) >= 4.5, "{nome}: texto_fraco/cartao");
            assert!(contraste_wcag(p.destaque_texto, p.destaque) >= 4.5, "{nome}: destaque_texto/destaque");
            assert!(contraste_wcag(p.status_ativo_texto, p.status_ativo_fundo) >= 4.5, "{nome}: status_ativo");
            assert!(contraste_wcag(p.status_pausado_texto, p.status_pausado_fundo) >= 4.5, "{nome}: status_pausado");
            assert!(contraste_wcag(p.erro_texto, p.cartao) >= 4.5, "{nome}: erro_texto/cartao");
            assert!(contraste_wcag(p.perigo_texto, p.perigo_fundo) >= 4.5, "{nome}: perigo");
            assert!(contraste_wcag(p.toggle_off, p.cartao) >= 3.0, "{nome}: toggle_off UI contrast");
        }
    }

    #[test]
    fn flyout_compacto_desenha_divisores_sutis_e_rotulos_concisos() {
        let est = estado_exemplo(1);
        let l = LayoutFlyout::calcular(96, &est);
        assert!(l.altura <= 470, "flyout deveria ficar mais enxuto (obtido {}px)", l.altura);
        assert!(TOGGLES.iter().all(|t| t.rotulo.len() <= 22), "rótulos de toggle devem ser curtos e limpos");

        let mut px = vec![0u8; (l.largura * l.altura * 4) as usize];
        desenhar_fundo_e_controles(&mut px, l.largura, l.altura, &l, &est, true, None);
        // Entre as linhas 0 e 1 do cartão de toggles deve existir divisória sutil distinta do fundo do cartão.
        let y_div = l.toggles_ret[0].y + l.toggles_ret[0].a - 1;
        let x_mid = l.toggles_cartao_ret.x + l.toggles_cartao_ret.l / 2;
        let off = ((y_div * l.largura + x_mid) * 4) as usize;
        let p = PALETA_ESCURA;
        let pixel_rgb = [px[off + 2], px[off + 1], px[off]];
        assert_ne!(pixel_rgb, p.cartao, "divisória sutil entre toggles não foi desenhada");
    }
}
