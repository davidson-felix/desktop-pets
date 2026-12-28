use crate::log;
use std::cell::Cell;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, FILETIME, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, GetCurrentProcessId, GetProcessTimes};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MessageBoxW, PostMessageW,
    RegisterWindowMessageW, SystemParametersInfoW, CHILDID_SELF, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND,
    GWL_STYLE, MB_ICONERROR, MB_OK, OBJID_WINDOW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WS_CAPTION,
};

/// Texto UTF-16 terminado em zero para a API do Windows.
pub fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub esquerda: i32,
    pub topo: i32,
    pub direita: i32,
    pub base: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub work_area: Area,
    pub dpi: u32,
}

unsafe fn monitor_info_de(mon: HMONITOR) -> MonitorInfo {
    let work_area = if !mon.is_null() {
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) != 0 {
            let r = mi.rcWork;
            Area { esquerda: r.left, topo: r.top, direita: r.right, base: r.bottom }
        } else {
            area_trabalho()
        }
    } else {
        area_trabalho()
    };
    let dpi = if !mon.is_null() {
        let (mut dx, mut dy) = (0u32, 0u32);
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx > 0 {
            dx.max(96)
        } else {
            GetDpiForSystem().max(96)
        }
    } else {
        GetDpiForSystem().max(96)
    };
    MonitorInfo { work_area, dpi }
}

pub fn monitor_do_ponto(x: i32, y: i32) -> MonitorInfo {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        monitor_info_de(mon)
    }
}

pub fn monitor_da_janela(hwnd: HWND) -> MonitorInfo {
    unsafe {
        if hwnd.is_null() {
            return monitor_info_de(null_mut());
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        monitor_info_de(mon)
    }
}

/// Fator de DPI (1.0 = 100%) guardado como bits de f32; fica 1.0 se o processo não virar ciente de DPI (e nos testes).
static FATOR_DPI: AtomicU32 = AtomicU32::new(0x3F80_0000);

/// Desenha em pixels físicos: sem isso o Windows estica a janela do pet pela escala da tela e borra o pixel art.
pub fn ativar_dpi() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            log::registrar(&format!("SetProcessDpiAwarenessContext falhou ({})", GetLastError()));
            return;
        }
        FATOR_DPI.store((GetDpiForSystem() as f32 / 96.0).to_bits(), Ordering::Relaxed);
    }
}

pub fn fator_dpi() -> f32 {
    f32::from_bits(FATOR_DPI.load(Ordering::Relaxed))
}

/// DPI efetivo do monitor onde o cursor está (mínimo 96 = 100%).
pub fn dpi_do_monitor_do_cursor() -> u32 {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let (mut dx, mut dy) = (0u32, 0u32);
                if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 && dx > 0 {
                    return dx.max(96);
                }
            }
        }
        GetDpiForSystem().max(96)
    }
}

/// Área útil do monitor onde o cursor está (descontando a barra de tarefas desse monitor).
pub fn area_trabalho_do_cursor() -> Area {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let mut mi: MONITORINFO = zeroed();
                mi.cbSize = size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(mon, &mut mi) != 0 {
                    let r = mi.rcWork;
                    return Area { esquerda: r.left, topo: r.top, direita: r.right, base: r.bottom };
                }
            }
        }
    }
    area_trabalho()
}

/// Área útil do monitor principal (tela menos a barra de tarefas).
pub fn area_trabalho() -> Area {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut RECT as *mut c_void, 0) };
    if ok == 0 {
        log::registrar("SPI_GETWORKAREA falhou; usando a tela inteira");
        return unsafe { Area { esquerda: 0, topo: 0, direita: GetSystemMetrics(SM_CXSCREEN), base: GetSystemMetrics(SM_CYSCREEN) } };
    }
    Area { esquerda: r.left, topo: r.top, direita: r.right, base: r.bottom }
}

/// Jogo, vídeo em tela cheia ou modo apresentação.
/// Já registrou falha de SHQueryUserNotificationState; zera quando a consulta volta a funcionar.
static AVISOU_TELA_CHEIA: AtomicBool = AtomicBool::new(false);

/// Verdadeiro se a janela cobre todo o monitor e não tem barra de título (jogo/vídeo sem borda).
pub fn e_tela_cheia_sem_borda(win: RECT, monitor: RECT, estilo: u32) -> bool {
    win.left <= monitor.left
        && win.top <= monitor.top
        && win.right >= monitor.right
        && win.bottom >= monitor.bottom
        && (estilo & WS_CAPTION) == 0
}

fn janela_tela_cheia_sem_borda() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if !janela_externa_valida(hwnd) {
            return false;
        }
        let mut win_rect: RECT = zeroed();
        if GetWindowRect(hwnd, &mut win_rect) == 0 {
            return false;
        }
        let estilo = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return false;
        }
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        e_tela_cheia_sem_borda(win_rect, mi.rcMonitor, estilo)
    }
}

pub fn tela_cheia() -> bool {
    let mut estado = 0;
    let hr = unsafe { SHQueryUserNotificationState(&mut estado) };
    if hr != 0 {
        if !AVISOU_TELA_CHEIA.swap(true, Ordering::Relaxed) {
            log::registrar(&format!("SHQueryUserNotificationState falhou (0x{hr:08X})"));
        }
    } else {
        AVISOU_TELA_CHEIA.store(false, Ordering::Relaxed);
        if matches!(estado, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE) {
            return true;
        }
    }
    janela_tela_cheia_sem_borda()
}

/// Telemetria do processo em tempo real (RAM privada em MB e CPU normalizada pelos núcleos).
#[derive(Clone, Copy, Debug, Default)]
pub struct Telemetria {
    pub ram_mb: f32,
    pub cpu_pct: f32,
}

/// Private Working Set em bytes (coluna Memória do Gerenciador de Tarefas); cai para PrivateUsage se indisponível.
pub fn ram_privada_bytes() -> u64 {
    unsafe {
        let proc = GetCurrentProcess();
        let mut ex2: PROCESS_MEMORY_COUNTERS_EX2 = zeroed();
        ex2.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        if K32GetProcessMemoryInfo(
            proc,
            &mut ex2 as *mut PROCESS_MEMORY_COUNTERS_EX2 as *mut PROCESS_MEMORY_COUNTERS,
            ex2.cb,
        ) != 0
            && ex2.PrivateWorkingSetSize > 0
        {
            return ex2.PrivateWorkingSetSize as u64;
        }
        let mut ex: PROCESS_MEMORY_COUNTERS_EX = zeroed();
        ex.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        if K32GetProcessMemoryInfo(
            proc,
            &mut ex as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            ex.cb,
        ) != 0
        {
            return ex.PrivateUsage as u64;
        }
        0
    }
}

fn filetime_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn tempo_processo_100ns() -> u64 {
    unsafe {
        let (mut criacao, mut saida, mut kernel, mut usuario): (FILETIME, FILETIME, FILETIME, FILETIME) =
            (zeroed(), zeroed(), zeroed(), zeroed());
        if GetProcessTimes(GetCurrentProcess(), &mut criacao, &mut saida, &mut kernel, &mut usuario) != 0 {
            filetime_u64(kernel).saturating_add(filetime_u64(usuario))
        } else {
            0
        }
    }
}

/// Percentual de CPU do processo no intervalo, dividido pelo número de núcleos lógicos e limitado a 0..=100.
pub fn calcular_cpu_pct(delta_proc_100ns: u64, delta_wall_100ns: u64, nucleos: f64) -> f32 {
    if delta_wall_100ns == 0 || nucleos <= 0.0 {
        return 0.0;
    }
    let pct = (delta_proc_100ns as f64 / (delta_wall_100ns as f64 * nucleos)) * 100.0;
    (pct as f32).clamp(0.0, 100.0)
}

pub struct MedidorCpu {
    prev_proc_100ns: u64,
    prev_wall: Instant,
    nucleos: f64,
}

impl MedidorCpu {
    pub fn novo() -> Self {
        let nucleos = std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(1.0);
        Self { prev_proc_100ns: tempo_processo_100ns(), prev_wall: Instant::now(), nucleos }
    }

    pub fn ler(&mut self) -> Telemetria {
        let agora = Instant::now();
        let proc_agora = tempo_processo_100ns();
        let delta_wall_100ns = (agora.saturating_duration_since(self.prev_wall).as_nanos() / 100).min(u64::MAX as u128) as u64;
        let delta_proc_100ns = proc_agora.saturating_sub(self.prev_proc_100ns);
        self.prev_wall = agora;
        self.prev_proc_100ns = proc_agora;
        Telemetria {
            ram_mb: ram_privada_bytes() as f32 / (1024.0 * 1024.0),
            cpu_pct: calcular_cpu_pct(delta_proc_100ns, delta_wall_100ns, self.nucleos),
        }
    }
}

/// Anexa ao console do processo pai quando o executável GUI é chamado em modo CLI (ignora se não houver console).
pub fn anexar_console_pai() {
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Posição atual do cursor em coordenadas de tela.
pub fn posicao_cursor() -> Option<(i32, i32)> {
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

/// Usable top edge of an active window where an overlay entity can perch or walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BordaJanela {
    pub esquerda: i32,
    pub direita: i32,
    pub topo: i32,
}

const LARGURA_MIN_BORDA_PX: i32 = 160;

/// Valida e recorta horizontalmente o topo da janela ativa dentro da área útil da tela.
pub fn borda_valida(rect: RECT, area: &Area, altura_pet: i32) -> Option<BordaJanela> {
    if rect.top < area.topo + altura_pet || rect.bottom <= rect.top {
        return None;
    }
    let esquerda = rect.left.clamp(area.esquerda, area.direita);
    let direita = rect.right.clamp(area.esquerda, area.direita);
    if direita - esquerda < LARGURA_MIN_BORDA_PX {
        return None;
    }
    Some(BordaJanela { esquerda, direita, topo: rect.top })
}

static JANELA_ATIVA_MUDOU: AtomicBool = AtomicBool::new(true);

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _dwms_event_time: u32,
) {
    if id_object == OBJID_WINDOW && id_child == CHILDID_SELF as i32 {
        JANELA_ATIVA_MUDOU.store(true, Ordering::Relaxed);
    }
}

/// Escuta trocas de foco e movimentação da janela em primeiro plano via WinEventHook.
pub struct RastreadorJanelaAtiva {
    hook_foco: HWINEVENTHOOK,
    hook_pos: HWINEVENTHOOK,
    ativo: bool,
    ultima_borda: Cell<Option<BordaJanela>>,
    ultimo_altura_pet: Cell<i32>,
}

impl RastreadorJanelaAtiva {
    pub fn vazio() -> Self {
        Self {
            hook_foco: null_mut(),
            hook_pos: null_mut(),
            ativo: false,
            ultima_borda: Cell::new(None),
            ultimo_altura_pet: Cell::new(0),
        }
    }

    pub fn novo() -> Self {
        let mut rastreador = Self::vazio();
        rastreador.definir_ativo(true);
        rastreador
    }

    #[cfg(test)]
    pub fn ativo(&self) -> bool {
        self.ativo
    }

    pub fn definir_ativo(&mut self, ativo: bool) {
        if ativo == self.ativo {
            return;
        }
        if ativo {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            unsafe {
                self.hook_foco = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
                self.hook_pos = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    null_mut(),
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                );
            }
            self.ativo = true;
            JANELA_ATIVA_MUDOU.store(true, Ordering::Relaxed);
            self.ultima_borda.set(None);
        } else {
            unsafe {
                if !self.hook_foco.is_null() {
                    UnhookWinEvent(self.hook_foco);
                    self.hook_foco = null_mut();
                }
                if !self.hook_pos.is_null() {
                    UnhookWinEvent(self.hook_pos);
                    self.hook_pos = null_mut();
                }
            }
            self.ativo = false;
            self.ultima_borda.set(None);
        }
    }

    pub fn borda_ativa(&self, _area: &Area, altura_pet: i32) -> Option<BordaJanela> {
        if !self.ativo {
            return None;
        }
        if JANELA_ATIVA_MUDOU.swap(false, Ordering::Relaxed) || self.ultimo_altura_pet.get() != altura_pet {
            let borda = unsafe {
                let hwnd = GetForegroundWindow();
                if !janela_externa_valida(hwnd) {
                    None
                } else {
                    let mut rect: RECT = zeroed();
                    let hr = DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                        &mut rect as *mut RECT as *mut c_void,
                        size_of::<RECT>() as u32,
                    );
                    if hr != 0 && GetWindowRect(hwnd, &mut rect) == 0 {
                        None
                    } else {
                        let mon_area = monitor_da_janela(hwnd).work_area;
                        borda_valida(rect, &mon_area, altura_pet)
                    }
                }
            };
            self.ultima_borda.set(borda);
            self.ultimo_altura_pet.set(altura_pet);
        }
        self.ultima_borda.get()
    }
}

impl Drop for RastreadorJanelaAtiva {
    fn drop(&mut self) {
        self.definir_ativo(false);
    }
}

fn e_classe_shell(classe: &[u16]) -> bool {
    const IGNORAR: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
    IGNORAR
        .iter()
        .any(|&nome| classe.len() == nome.len() && classe.iter().copied().zip(nome.encode_utf16()).all(|(a, b)| a == b))
}

unsafe fn janela_externa_valida(hwnd: HWND) -> bool {
    if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return false;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 || pid == GetCurrentProcessId() {
        return false;
    }
    let mut classe = [0u16; 64];
    let n = GetClassNameW(hwnd, classe.as_mut_ptr(), classe.len() as i32);
    if n > 0 {
        let len = (n as usize).min(classe.len());
        if e_classe_shell(&classe[..len]) {
            return false;
        }
    }
    true
}

const REG_RUN_SUBCHAVE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const REG_RUN_VALOR: &str = "DesktopPets";

fn formatar_comando_inicializacao(exe: &Path) -> String {
    format!("\"{}\"", exe.to_string_lossy())
}

pub fn iniciar_com_windows() -> bool {
    let subchave = w(REG_RUN_SUBCHAVE);
    let nome = w(REG_RUN_VALOR);
    let mut tam: u32 = 0;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subchave.as_ptr(),
            nome.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut tam,
        )
    };
    ok == 0 && tam > size_of::<u16>() as u32
}

pub fn definir_iniciar_com_windows(ativo: bool) -> Result<(), String> {
    let subchave = w(REG_RUN_SUBCHAVE);
    let nome = w(REG_RUN_VALOR);
    if ativo {
        let exe = std::env::current_exe().map_err(|e| format!("current_exe falhou: {e}"))?;
        let cmd = w(&formatar_comando_inicializacao(&exe));
        let mut hkey: HKEY = null_mut();
        let st = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subchave.as_ptr(),
                0,
                null_mut(),
                0,
                KEY_SET_VALUE,
                null(),
                &mut hkey,
                null_mut(),
            )
        };
        if st != 0 {
            return Err(format!("RegCreateKeyExW falhou ({st})"));
        }
        let bytes = (cmd.len() * size_of::<u16>()) as u32;
        let st_set = unsafe { RegSetValueExW(hkey, nome.as_ptr(), 0, REG_SZ, cmd.as_ptr() as *const u8, bytes) };
        unsafe { RegCloseKey(hkey) };
        if st_set != 0 {
            return Err(format!("RegSetValueExW falhou ({st_set})"));
        }
        Ok(())
    } else {
        let mut hkey: HKEY = null_mut();
        let st = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subchave.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) };
        if st == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if st != 0 {
            return Err(format!("RegOpenKeyExW falhou ({st})"));
        }
        let st_del = unsafe { RegDeleteValueW(hkey, nome.as_ptr()) };
        unsafe { RegCloseKey(hkey) };
        if st_del != 0 && st_del != ERROR_FILE_NOT_FOUND {
            return Err(format!("RegDeleteValueW falhou ({st_del})"));
        }
        Ok(())
    }
}

pub fn focar_instancia_existente() -> bool {
    let classe = w("DesktopPetsHost");
    let hwnd = unsafe { FindWindowW(classe.as_ptr(), null()) };
    if hwnd.is_null() {
        return false;
    }
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != 0 {
        unsafe { AllowSetForegroundWindow(pid) };
    }
    let msg = unsafe { RegisterWindowMessageW(w("DesktopPetsActivateUI").as_ptr()) };
    if msg == 0 {
        return false;
    }
    unsafe { PostMessageW(hwnd, msg, 0, 0) != 0 }
}

/// Falso se outra cópia já está aberta. O mutex fica aberto até o processo sair (de propósito).
pub fn instancia_unica() -> bool {
    let nome = w("Local\\DesktopPetsApp");
    let h = unsafe { CreateMutexW(null(), 0, nome.as_ptr()) };
    if h.is_null() {
        log::registrar("CreateMutexW falhou; seguindo sem trava de instância única");
        return true;
    }
    (unsafe { GetLastError() }) != ERROR_ALREADY_EXISTS
}

pub fn mensagem_erro(texto: &str) {
    let (t, titulo) = (w(texto), w("Desktop Pets"));
    unsafe { MessageBoxW(null_mut(), t.as_ptr(), titulo.as_ptr(), MB_ICONERROR | MB_OK) };
}

#[cfg(test)]
mod testes {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::WS_POPUP;

    #[test]
    fn detecta_tela_cheia_sem_borda_e_ignora_maximizada_ou_parcial() {
        let mon = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let borda_zero = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert!(e_tela_cheia_sem_borda(borda_zero, mon, WS_POPUP));

        let excede = RECT { left: -1, top: -1, right: 1921, bottom: 1081 };
        assert!(e_tela_cheia_sem_borda(excede, mon, 0));

        assert!(!e_tela_cheia_sem_borda(borda_zero, mon, WS_CAPTION));

        let parcial = RECT { left: 100, top: 100, right: 1800, bottom: 900 };
        assert!(!e_tela_cheia_sem_borda(parcial, mon, WS_POPUP));
    }

    #[test]
    fn ram_privada_do_processo_e_positiva() {
        assert!(ram_privada_bytes() > 0);
    }

    #[test]
    fn calculo_de_cpu_trata_zero_nucleos_e_teto() {
        assert_eq!(calcular_cpu_pct(1_000, 0, 4.0), 0.0);
        assert_eq!(calcular_cpu_pct(1_000, 1_000, 0.0), 0.0);

        let um_nucleo_em_quatro = calcular_cpu_pct(10_000_000, 10_000_000, 4.0);
        assert!((um_nucleo_em_quatro - 25.0).abs() < 0.01, "esperado ~25%, veio {um_nucleo_em_quatro}");

        assert_eq!(calcular_cpu_pct(90_000_000, 10_000_000, 4.0), 100.0);
    }

    #[test]
    fn borda_valida_rejeita_topo_alto_ou_estreita_e_recorta_na_area() {
        let area = Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 };
        let ok = RECT { left: 200, top: 200, right: 1200, bottom: 900 };
        assert_eq!(borda_valida(ok, &area, 120), Some(BordaJanela { esquerda: 200, direita: 1200, topo: 200 }));

        let maximizada = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        assert_eq!(borda_valida(maximizada, &area, 120), None);

        let estreita = RECT { left: 200, top: 200, right: 350, bottom: 600 };
        assert_eq!(borda_valida(estreita, &area, 120), None);

        let invertida = RECT { left: 200, top: 400, right: 800, bottom: 400 };
        assert_eq!(borda_valida(invertida, &area, 120), None);

        let parcialmente_fora = RECT { left: -100, top: 150, right: 2000, bottom: 800 };
        assert_eq!(borda_valida(parcialmente_fora, &area, 120), Some(BordaJanela { esquerda: 0, direita: 1920, topo: 150 }));
    }

    #[test]
    fn borda_valida_funciona_em_monitor_secundario_e_coordenadas_negativas() {
        let mon_dir = Area { esquerda: 1920, topo: 0, direita: 3840, base: 1040 };
        let win_dir = RECT { left: 2100, top: 220, right: 3200, bottom: 900 };
        assert_eq!(
            borda_valida(win_dir, &mon_dir, 120),
            Some(BordaJanela { esquerda: 2100, direita: 3200, topo: 220 })
        );

        let mon_esq = Area { esquerda: -1920, topo: 0, direita: 0, base: 1040 };
        let win_esq = RECT { left: -1600, top: 180, right: 100, bottom: 800 };
        assert_eq!(
            borda_valida(win_esq, &mon_esq, 120),
            Some(BordaJanela { esquerda: -1600, direita: 0, topo: 180 })
        );
    }

    #[test]
    fn monitor_do_ponto_e_da_janela_retornam_area_e_dpi_validos() {
        let m_pt = monitor_do_ponto(0, 0);
        assert!(m_pt.work_area.direita > m_pt.work_area.esquerda);
        assert!(m_pt.work_area.base > m_pt.work_area.topo);
        assert!(m_pt.dpi >= 96);

        let m_win = monitor_da_janela(null_mut());
        assert!(m_win.work_area.direita > m_win.work_area.esquerda);
        assert!(m_win.dpi >= 96);
    }

    #[test]
    fn e_classe_shell_compara_utf16_sem_alocar() {
        let para_utf16 = |s: &str| -> Vec<u16> { s.encode_utf16().collect() };
        assert!(e_classe_shell(&para_utf16("Progman")));
        assert!(e_classe_shell(&para_utf16("WorkerW")));
        assert!(e_classe_shell(&para_utf16("Shell_TrayWnd")));
        assert!(e_classe_shell(&para_utf16("Shell_SecondaryTrayWnd")));
        assert!(!e_classe_shell(&para_utf16("Notepad")));
        assert!(!e_classe_shell(&para_utf16("Shell_Tray")));
        assert!(!e_classe_shell(&[]));
    }

    #[test]
    fn rastreador_vazio_nao_ativa_hook_e_alterna_estado() {
        let area = Area { esquerda: 0, topo: 0, direita: 1920, base: 1040 };
        let mut r = RastreadorJanelaAtiva::vazio();
        assert!(!r.ativo());
        assert_eq!(r.borda_ativa(&area, 100), None);
        r.definir_ativo(true);
        assert!(r.ativo());
        r.definir_ativo(false);
        assert!(!r.ativo());
        assert_eq!(r.borda_ativa(&area, 100), None);
    }

    #[test]
    fn comando_inicializacao_coloca_aspas_no_caminho() {
        let sample = Path::new("Apps").join("Desktop Pets").join("desktop-pets.exe");
        let cmd = formatar_comando_inicializacao(&sample);
        assert_eq!(cmd, format!("\"{}\"", sample.display()));
    }
}
