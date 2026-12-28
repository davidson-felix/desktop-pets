use crate::atlas::Quadro;
use crate::log;
use crate::selo::{self, Marca, MARGEM_PX};
use crate::sistema::w;
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, ReleaseCapture, SetCapture, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
};
use windows_sys::Win32::UI::Shell::NIN_SELECT;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const WM_BANDEJA: u32 = WM_APP + 1;
const NIN_KEYSELECT: u32 = 0x0401;
const ID_ATALHO_COMEMORAR: i32 = 1;
const ID_ATALHO_COMEMORAR_ALT: i32 = 2;
const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;

/// Quanto o mouse precisa andar com o botão apertado para virar arrasto (abaixo disso é clique).
const LIMIAR_ARRASTO_PX: i32 = 4;
const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;

static CLASSE_HOST: Once = Once::new();
static CLASSE_HOST_OK: AtomicBool = AtomicBool::new(false);
static CLASSE_PET: Once = Once::new();
static CLASSE_PET_OK: AtomicBool = AtomicBool::new(false);

static MSG_TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
static MSG_ATIVAR_UI: OnceLock<u32> = OnceLock::new();

fn msg_taskbar_created() -> u32 {
    *MSG_TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w("TaskbarCreated").as_ptr()) })
}

fn msg_ativar_ui() -> u32 {
    *MSG_ATIVAR_UI.get_or_init(|| unsafe { RegisterWindowMessageW(w("DesktopPetsActivateUI").as_ptr()) })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventoEntrada {
    BandejaEsquerdo,
    BandejaDireito,
    BandejaRecriada,
    AbrirUI,
    DisplayMudou,
    TemaMudou,
    ComandoBandeja(crate::bandeja::Comando),
    CliquePet(usize),
    DuploCliquePet(usize),
    ArrastoPet { id: usize, x: i32, y: i32 },
    SoltouPet(usize),
    AtalhoComemorar,
}

/// Botão apertado sobre um pet: qual pet, cursor e janela no momento do aperto, em coordenadas de tela.
#[derive(Clone, Copy)]
struct ApertoAtivo {
    pet_id: usize,
    cursor: POINT,
    janela: POINT,
    arrastando: bool,
}

thread_local! {
    static EVENTOS: RefCell<Vec<EventoEntrada>> = const { RefCell::new(Vec::new()) };
    static APERTO: RefCell<Option<ApertoAtivo>> = const { RefCell::new(None) };
}

fn registrar_evento(ev: EventoEntrada) {
    EVENTOS.with(|lista| {
        let mut v = lista.borrow_mut();
        if let EventoEntrada::ArrastoPet { id, x, y } = ev {
            if let Some(EventoEntrada::ArrastoPet { id: ultimo_id, x: lx, y: ly }) = v.last_mut() {
                if *ultimo_id == id {
                    *lx = x;
                    *ly = y;
                    return;
                }
            }
        }
        v.push(ev);
    });
}

/// Registra um evento na fila global de entrada da thread da UI.
pub fn registrar_evento_externo(ev: EventoEntrada) {
    registrar_evento(ev);
}

/// Devolve todos os eventos acumulados desde a última chamada, em ordem.
pub fn drenar_eventos() -> Vec<EventoEntrada> {
    EVENTOS.with(|lista| std::mem::take(&mut *lista.borrow_mut()))
}

fn cursor() -> POINT {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    p
}

unsafe fn pet_id_de(hwnd: HWND) -> Option<usize> {
    let raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    (raw > 0).then(|| (raw - 1) as usize)
}

unsafe fn apertar(hwnd: HWND) {
    let Some(pet_id) = pet_id_de(hwnd) else { return };
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    GetWindowRect(hwnd, &mut r);
    APERTO.with(|c| {
        *c.borrow_mut() = Some(ApertoAtivo {
            pet_id,
            cursor: cursor(),
            janela: POINT { x: r.left, y: r.top },
            arrastando: false,
        });
    });
    SetCapture(hwnd);
}

fn mover_arrasto_para(p: POINT) {
    let ev = APERTO.with(|c| {
        let mut slot = c.borrow_mut();
        let a = slot.as_mut()?;
        let (dx, dy) = (p.x - a.cursor.x, p.y - a.cursor.y);
        if !a.arrastando && dx.abs() + dy.abs() < LIMIAR_ARRASTO_PX {
            return None;
        }
        a.arrastando = true;
        Some(EventoEntrada::ArrastoPet { id: a.pet_id, x: a.janela.x + dx, y: a.janela.y + dy })
    });
    if let Some(e) = ev {
        registrar_evento(e);
    }
}

fn mover_arrasto() {
    mover_arrasto_para(cursor());
}

fn limpar_aperto() {
    APERTO.with(|c| *c.borrow_mut() = None);
}

/// Fim do aperto (botão solto ou captura perdida): arrasto vira "soltou", aperto parado vira clique.
fn terminar_aperto(e_clique: bool) {
    match APERTO.with(|c| c.borrow_mut().take()) {
        Some(a) if a.arrastando => registrar_evento(EventoEntrada::SoltouPet(a.pet_id)),
        Some(a) if e_clique => registrar_evento(EventoEntrada::CliquePet(a.pet_id)),
        _ => {}
    }
}

fn eh_immersive_color_set_utf16(unidades: &[u16]) -> bool {
    const ALVO: &[u8] = b"immersivecolorset";
    unidades.len() == ALVO.len()
        && unidades
            .iter()
            .zip(ALVO.iter())
            .all(|(&u, &b)| u <= 127 && (u as u8).to_ascii_lowercase() == b)
}

unsafe fn lparam_eh_immersive_color_set(lp: LPARAM) -> bool {
    if lp == 0 {
        return false;
    }
    let ptr = lp as *const u16;
    let mut len = 0usize;
    while len < 32 && *ptr.add(len) != 0 {
        len += 1;
    }
    if len == 32 && *ptr.add(len) != 0 {
        return false;
    }
    eh_immersive_color_set_utf16(std::slice::from_raw_parts(ptr, len))
}

unsafe extern "system" fn wndproc_host(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_BANDEJA => {
            match (lp & 0xFFFF) as u32 {
                WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => registrar_evento(EventoEntrada::BandejaEsquerdo),
                WM_RBUTTONUP => registrar_evento(EventoEntrada::BandejaDireito),
                _ => {}
            }
            0
        }
        WM_HOTKEY if wp == ID_ATALHO_COMEMORAR as usize || wp == ID_ATALHO_COMEMORAR_ALT as usize => {
            registrar_evento(EventoEntrada::AtalhoComemorar);
            0
        }
        WM_DISPLAYCHANGE => {
            registrar_evento(EventoEntrada::DisplayMudou);
            0
        }
        WM_SETTINGCHANGE => {
            if wp == SPI_SETWORKAREA as usize {
                registrar_evento(EventoEntrada::DisplayMudou);
            } else if lparam_eh_immersive_color_set(lp) {
                registrar_evento(EventoEntrada::TemaMudou);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        m if m != 0 && m == msg_taskbar_created() => {
            registrar_evento(EventoEntrada::BandejaRecriada);
            0
        }
        m if m != 0 && m == msg_ativar_ui() => {
            registrar_evento(EventoEntrada::AbrirUI);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            apertar(hwnd);
            0
        }
        WM_LBUTTONDBLCLK => {
            limpar_aperto();
            if let Some(pet_id) = pet_id_de(hwnd) {
                registrar_evento(EventoEntrada::DuploCliquePet(pet_id));
            }
            0
        }
        WM_MOUSEMOVE => {
            mover_arrasto();
            0
        }
        WM_LBUTTONUP => {
            mover_arrasto();
            terminar_aperto(true);
            ReleaseCapture();
            0
        }
        WM_CAPTURECHANGED => {
            terminar_aperto(false);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn tentar_registrar_atalho(
    mut tentar: impl FnMut(i32, u32) -> Result<(), u32>,
) -> Result<i32, u32> {
    let mod_primario = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;
    match tentar(ID_ATALHO_COMEMORAR, mod_primario) {
        Ok(()) => Ok(ID_ATALHO_COMEMORAR),
        Err(ERROR_HOTKEY_ALREADY_REGISTERED) => {
            let mod_alt = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
            tentar(ID_ATALHO_COMEMORAR_ALT, mod_alt).map(|()| ID_ATALHO_COMEMORAR_ALT)
        }
        Err(e) => Err(e),
    }
}

/// Janela oculta que recebe mensagens da bandeja e atalhos globais, independente das janelas de cada pet.
pub struct JanelaHost {
    hwnd: HWND,
    atalho_id: Option<i32>,
}

impl JanelaHost {
    pub fn criar() -> Result<JanelaHost, String> {
        unsafe {
            let inst = GetModuleHandleW(null());
            let classe = w("DesktopPetsHost");
            CLASSE_HOST.call_once(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc_host),
                    hInstance: inst,
                    lpszClassName: classe.as_ptr(),
                    ..std::mem::zeroed()
                };
                if RegisterClassW(&wc) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS {
                    CLASSE_HOST_OK.store(true, Ordering::Relaxed);
                }
            });
            if !CLASSE_HOST_OK.load(Ordering::Relaxed) {
                return Err(format!("RegisterClassW (DesktopPetsHost) falhou ({})", GetLastError()));
            }
            let titulo = w("Desktop Pets");
            let hwnd = CreateWindowExW(
                0,
                classe.as_ptr(),
                titulo.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            if hwnd.is_null() {
                return Err(format!("CreateWindowExW (DesktopPetsHost) falhou ({})", GetLastError()));
            }
            Ok(JanelaHost { hwnd, atalho_id: None })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Registra ou remove o atalho global `Ctrl+Alt+G` (com fallback `Ctrl+Alt+Shift+G` no erro 1409).
    pub fn registrar_atalho(&mut self, ativo: bool) -> Result<(), u32> {
        if !ativo {
            if let Some(id) = self.atalho_id.take() {
                unsafe { UnregisterHotKey(self.hwnd, id) };
            }
            return Ok(());
        }
        if self.atalho_id.is_some() {
            return Ok(());
        }
        let hwnd = self.hwnd;
        let res = tentar_registrar_atalho(|id, mods| unsafe {
            if RegisterHotKey(hwnd, id, mods, b'G' as u32) != 0 {
                Ok(())
            } else {
                Err(GetLastError())
            }
        });
        match res {
            Ok(id) => {
                self.atalho_id = Some(id);
                Ok(())
            }
            Err(err) => {
                log::registrar(&format!("RegisterHotKey (Ctrl+Alt+G / fallback) falhou ({err})"));
                Err(err)
            }
        }
    }
}

impl Drop for JanelaHost {
    fn drop(&mut self) {
        unsafe {
            if let Some(id) = self.atalho_id.take() {
                UnregisterHotKey(self.hwnd, id);
            }
            DestroyWindow(self.hwnd);
        }
    }
}

/// Janela em camadas do tamanho de um quadro mais a margem do selo no topo. Pixels com alfa 0 deixam o clique
/// passar para o que está atrás.
pub struct Janela {
    hwnd: HWND,
    dc: HDC,
    bmp: HBITMAP,
    bmp_antigo: HGDIOBJ,
    bits: *mut u8,
    largura: u32,
    altura: u32,
    visivel: bool,
    /// Já registrou falha de UpdateLayeredWindow; zera quando o desenho volta a funcionar.
    avisou_desenho: bool,
}

impl Janela {
    pub fn criar(id: usize, largura: u32, altura_quadro: u32) -> Result<Janela, String> {
        let altura = altura_quadro + MARGEM_PX;
        unsafe {
            let inst = GetModuleHandleW(null());
            let classe = w("DesktopPetsPet");
            CLASSE_PET.call_once(|| {
                let wc = WNDCLASSW {
                    style: CS_DBLCLKS,
                    lpfnWndProc: Some(wndproc),
                    hInstance: inst,
                    lpszClassName: classe.as_ptr(),
                    hCursor: LoadCursorW(null_mut(), IDC_HAND),
                    ..std::mem::zeroed()
                };
                if RegisterClassW(&wc) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS {
                    CLASSE_PET_OK.store(true, Ordering::Relaxed);
                }
            });
            if !CLASSE_PET_OK.load(Ordering::Relaxed) {
                return Err(format!("RegisterClassW (DesktopPetsPet) falhou ({})", GetLastError()));
            }
            let titulo = w("Desktop Pets");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                classe.as_ptr(),
                titulo.as_ptr(),
                WS_POPUP,
                0,
                0,
                largura as i32,
                altura as i32,
                null_mut(),
                null_mut(),
                inst,
                null(),
            );
            if hwnd.is_null() {
                return Err(format!("CreateWindowExW falhou ({})", GetLastError()));
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (id + 1) as isize);
            let (dc, bmp, bmp_antigo, bits) = match criar_superficie(largura, altura) {
                Ok(s) => s,
                Err(e) => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    DestroyWindow(hwnd);
                    return Err(e);
                }
            };
            Ok(Janela { hwnd, dc, bmp, bmp_antigo, bits, largura, altura, visivel: false, avisou_desenho: false })
        }
    }

    /// Move a janela sem reenviar pixels (caminho quente quando o quadro do atlas não mudou).
    pub fn mover(&mut self, x: i32, y: i32) {
        let destino = POINT { x, y: y - MARGEM_PX as i32 };
        let ok = unsafe { UpdateLayeredWindow(self.hwnd, null_mut(), &destino, null(), null_mut(), null(), 0, null(), 0) };
        if ok != 0 {
            self.avisou_desenho = false;
        } else if !self.avisou_desenho {
            log::registrar(&format!("UpdateLayeredWindow (mover) falhou ({})", unsafe { GetLastError() }));
            self.avisou_desenho = true;
        }
        self.mostrar(true);
    }

    /// Desenha o quadro com o canto superior esquerdo em (x, y) e a marca (selo ou balão), se houver, logo acima.
    pub fn desenhar(&mut self, q: &Quadro, x: i32, y: i32, marca: Option<Marca<'_>>) {
        let total = (self.largura * self.altura * 4) as usize;
        let margem = (self.largura * MARGEM_PX * 4) as usize;
        if q.bgra.len() != total - margem {
            log::registrar(&format!("quadro {}x{} não cabe na janela {}x{}", q.largura, q.altura, self.largura, self.altura));
            return;
        }
        unsafe {
            let pixels = std::slice::from_raw_parts_mut(self.bits, total);
            pixels[..margem].fill(0);
            pixels[margem..].copy_from_slice(&q.bgra);
            match marca {
                Some(Marca::Selo(s)) => selo::desenhar(&mut pixels[..margem], self.largura, s),
                Some(Marca::Balao(t)) => selo::desenhar_balao(&mut pixels[..margem], self.largura, t),
                None => {}
            }
            let origem = POINT { x: 0, y: 0 };
            let destino = POINT { x, y: y - MARGEM_PX as i32 };
            let tamanho = SIZE { cx: self.largura as i32, cy: self.altura as i32 };
            let mistura = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ok = UpdateLayeredWindow(self.hwnd, null_mut(), &destino, &tamanho, self.dc, &origem, 0, &mistura, ULW_ALPHA);
            if ok != 0 {
                self.avisou_desenho = false;
            } else if !self.avisou_desenho {
                log::registrar(&format!("UpdateLayeredWindow falhou ({})", GetLastError()));
                self.avisou_desenho = true;
            }
        }
        self.mostrar(true);
    }

    pub fn mostrar(&mut self, visivel: bool) {
        if visivel != self.visivel {
            unsafe { ShowWindow(self.hwnd, if visivel { SW_SHOWNOACTIVATE } else { SW_HIDE }) };
            self.visivel = visivel;
        }
    }

    /// Liga/desliga `WS_EX_TRANSPARENT` para o modo fantasma (cliques atravessam inclusive pixels opacos).
    pub fn definir_fantasma(&mut self, fantasma: bool) {
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let novo = if fantasma { ex | (WS_EX_TRANSPARENT as isize) } else { ex & !(WS_EX_TRANSPARENT as isize) };
            if novo != ex {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, novo);
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            }
        }
    }
}

impl Drop for Janela {
    fn drop(&mut self) {
        unsafe {
            if let Some(id) = pet_id_de(self.hwnd) {
                APERTO.with(|c| {
                    let mut slot = c.borrow_mut();
                    if slot.is_some_and(|a| a.pet_id == id) {
                        *slot = None;
                    }
                });
            }
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            SelectObject(self.dc, self.bmp_antigo);
            DeleteObject(self.bmp as HGDIOBJ);
            DeleteDC(self.dc);
        }
    }
}

/// DC de memória com um DIB de 32 bits de cima para baixo; devolve DC, bitmap, bitmap antigo e ponteiro para os pixels.
unsafe fn criar_superficie(largura: u32, altura: u32) -> Result<(HDC, HBITMAP, HGDIOBJ, *mut u8), String> {
    let tela = GetDC(null_mut());
    let dc = CreateCompatibleDC(tela);
    ReleaseDC(null_mut(), tela);
    if dc.is_null() {
        return Err(format!("CreateCompatibleDC falhou ({})", GetLastError()));
    }
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = largura as i32;
    bi.bmiHeader.biHeight = -(altura as i32);
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut c_void = null_mut();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if bmp.is_null() || bits.is_null() {
        if !bmp.is_null() {
            DeleteObject(bmp as HGDIOBJ);
        }
        DeleteDC(dc);
        return Err(format!("CreateDIBSection falhou ({})", GetLastError()));
    }
    let bmp_antigo = SelectObject(dc, bmp as HGDIOBJ);
    Ok((dc, bmp, bmp_antigo, bits as *mut u8))
}

/// Dorme até chegar qualquer mensagem Win32 ou vencer `timeout_ms` (evita acordar à toa em repouso).
pub fn esperar_mensagem(timeout_ms: u32) {
    unsafe {
        MsgWaitForMultipleObjects(0, null(), 0, timeout_ms, QS_ALLINPUT);
    }
}

/// Esvazia a fila de mensagens sem bloquear. Falso quando chega WM_QUIT.
pub fn processar_mensagens() -> bool {
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn drenar_eventos_preserva_ordem_e_agrupa_arrastos_consecutivos() {
        let _ = drenar_eventos();
        registrar_evento(EventoEntrada::BandejaEsquerdo);
        registrar_evento(EventoEntrada::ArrastoPet { id: 2, x: 10, y: 20 });
        registrar_evento(EventoEntrada::ArrastoPet { id: 2, x: 30, y: 40 });
        registrar_evento(EventoEntrada::SoltouPet(2));
        registrar_evento(EventoEntrada::CliquePet(0));
        registrar_evento(EventoEntrada::BandejaDireito);
        assert_eq!(
            drenar_eventos(),
            vec![
                EventoEntrada::BandejaEsquerdo,
                EventoEntrada::ArrastoPet { id: 2, x: 30, y: 40 },
                EventoEntrada::SoltouPet(2),
                EventoEntrada::CliquePet(0),
                EventoEntrada::BandejaDireito,
            ]
        );
        assert!(drenar_eventos().is_empty());
    }

    #[test]
    fn taskbar_created_e_evento_de_recriacao_funcionam() {
        let msg = msg_taskbar_created();
        assert_ne!(msg, 0);
        assert_eq!(msg, msg_taskbar_created());
        let _ = drenar_eventos();
        registrar_evento(EventoEntrada::BandejaRecriada);
        assert_eq!(drenar_eventos(), vec![EventoEntrada::BandejaRecriada]);
    }

    #[test]
    fn registrar_evento_externo_enfileira_novos_eventos_em_ordem() {
        use crate::bandeja::Comando;
        let _ = drenar_eventos();
        registrar_evento_externo(EventoEntrada::AbrirUI);
        registrar_evento_externo(EventoEntrada::DisplayMudou);
        registrar_evento_externo(EventoEntrada::TemaMudou);
        registrar_evento_externo(EventoEntrada::ComandoBandeja(Comando::IniciarComWindows));
        assert_eq!(
            drenar_eventos(),
            vec![
                EventoEntrada::AbrirUI,
                EventoEntrada::DisplayMudou,
                EventoEntrada::TemaMudou,
                EventoEntrada::ComandoBandeja(Comando::IniciarComWindows),
            ]
        );
    }

    #[test]
    fn maquina_de_estados_de_captura_respeita_limiar_capturechanged_e_duplo_clique() {
        let _ = drenar_eventos();
        limpar_aperto();

        // Movimento abaixo de LIMIAR_ARRASTO_PX (4) mantém aperto sem iniciar arrasto e soltar vira CliquePet.
        APERTO.with(|c| {
            *c.borrow_mut() = Some(ApertoAtivo {
                pet_id: 3,
                cursor: POINT { x: 100, y: 100 },
                janela: POINT { x: 200, y: 300 },
                arrastando: false,
            });
        });
        mover_arrasto_para(POINT { x: 102, y: 101 });
        assert!(drenar_eventos().is_empty());
        terminar_aperto(true);
        assert_eq!(drenar_eventos(), vec![EventoEntrada::CliquePet(3)]);

        // Movimento >= LIMIAR_ARRASTO_PX (4) inicia arrasto; WM_CAPTURECHANGED (false) emite SoltouPet.
        APERTO.with(|c| {
            *c.borrow_mut() = Some(ApertoAtivo {
                pet_id: 4,
                cursor: POINT { x: 100, y: 100 },
                janela: POINT { x: 200, y: 300 },
                arrastando: false,
            });
        });
        mover_arrasto_para(POINT { x: 102, y: 102 });
        assert_eq!(drenar_eventos(), vec![EventoEntrada::ArrastoPet { id: 4, x: 202, y: 302 }]);
        terminar_aperto(false);
        assert_eq!(drenar_eventos(), vec![EventoEntrada::SoltouPet(4)]);

        // WM_CAPTURECHANGED sem arrasto (terminar_aperto(false)) descarta sem emitir clique.
        APERTO.with(|c| {
            *c.borrow_mut() = Some(ApertoAtivo {
                pet_id: 5,
                cursor: POINT { x: 10, y: 10 },
                janela: POINT { x: 20, y: 20 },
                arrastando: false,
            });
        });
        terminar_aperto(false);
        assert!(drenar_eventos().is_empty());

        // WM_LBUTTONDBLCLK limpa APERTO para não gerar CliquePet no release seguinte.
        APERTO.with(|c| {
            *c.borrow_mut() = Some(ApertoAtivo {
                pet_id: 6,
                cursor: POINT { x: 10, y: 10 },
                janela: POINT { x: 20, y: 20 },
                arrastando: false,
            });
        });
        limpar_aperto();
        terminar_aperto(true);
        assert!(drenar_eventos().is_empty());
    }

    #[test]
    fn atalho_faz_fallback_para_ctrl_alt_shift_g_no_erro_1409() {
        let mut chamadas = Vec::new();
        let id = tentar_registrar_atalho(|id, mods| {
            chamadas.push((id, mods));
            if id == ID_ATALHO_COMEMORAR {
                Err(ERROR_HOTKEY_ALREADY_REGISTERED)
            } else {
                Ok(())
            }
        });
        assert_eq!(id, Ok(ID_ATALHO_COMEMORAR_ALT));
        assert_eq!(chamadas.len(), 2);
        assert_eq!(chamadas[1].1, MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT);

        let erro_outro = tentar_registrar_atalho(|_, _| Err(5));
        assert_eq!(erro_outro, Err(5));
    }

    #[test]
    fn detecta_immersive_color_set_case_insensitive() {
        let ok: Vec<u16> = "ImmersiveColorSet".encode_utf16().collect();
        let minusc: Vec<u16> = "immersivecolorset".encode_utf16().collect();
        let outro: Vec<u16> = "Environment".encode_utf16().collect();
        assert!(eh_immersive_color_set_utf16(&ok));
        assert!(eh_immersive_color_set_utf16(&minusc));
        assert!(!eh_immersive_color_set_utf16(&outro));
    }
}
