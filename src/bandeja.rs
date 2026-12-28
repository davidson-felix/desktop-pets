use crate::config::{Icone, ESCALA_G, ESCALA_M, ESCALA_MAX_HD, ESCALA_P};
use crate::janela::WM_BANDEJA;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetSystemMetrics, LoadIconW, LoadImageW, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR,
    SM_CXSMICON, SM_CYSMICON,
};

pub const ID_ICONE: u32 = 1;

pub const ESCALAS_BOTOES: [(&str, &str, f32); 4] = [
    ("P", "Small (S)", ESCALA_P),
    ("M", "Medium / Standard (M)", ESCALA_M),
    ("G", "Large / Native HD (L)", ESCALA_G),
    ("XG", "Maximum (XL · 100%)", ESCALA_MAX_HD),
];

pub fn indice_escala_mais_proxima(escala: f32) -> usize {
    ESCALAS_BOTOES
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (a.2 - escala).abs().total_cmp(&(b.2 - escala).abs()))
        .map(|(i, _)| i)
        .unwrap_or(1)
}

pub fn recurso_icone(icone: Icone) -> usize {
    match icone {
        Icone::Padrao => 1,
        Icone::Bot => 2,
        Icone::Orb => 3,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PetAtivoMenu {
    pub uid: usize,
    pub nome: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Comando {
    Galeria,
    AdicionarPet,
    RemoverPet(usize),
    CelebrateAll,
    ImportarPacote,
    Escala(f32),
    SentarJanela,
    ModoFoco,
    AtalhoComemorar,
    Fantasma,
    MinimizarBandeja,
    IniciarComWindows,
    Cantinho,
    Pausar,
    Sair,
}

/// Estado refletido pelo flyout da bandeja e pelos controles rápidos.
#[derive(Clone, Debug, PartialEq)]
pub struct EstadoMenu {
    pub cantinho: bool,
    pub pausado: bool,
    pub fantasma: bool,
    pub minimizar_para_bandeja: bool,
    pub galeria_minimizada: bool,
    pub escala: f32,
    pub sentar_janela: bool,
    pub modo_foco: bool,
    pub atalho_comemorar: bool,
    pub iniciar_com_windows: bool,
    pub atalho_erro: Option<u32>,
    pub resumo_telemetria: String,
    pub ativos: Vec<PetAtivoMenu>,
    pub pode_adicionar: bool,
}

impl Default for EstadoMenu {
    fn default() -> Self {
        Self {
            cantinho: true,
            pausado: false,
            fantasma: false,
            minimizar_para_bandeja: true,
            galeria_minimizada: false,
            escala: ESCALA_M,
            sentar_janela: false,
            modo_foco: false,
            atalho_comemorar: true,
            iniciar_com_windows: false,
            atalho_erro: None,
            resumo_telemetria: String::new(),
            ativos: Vec::new(),
            pode_adicionar: true,
        }
    }
}

pub struct Bandeja {
    hwnd: HWND,
    hicon: HICON,
    icone_custom: bool,
    recurso_id: usize,
    removido: bool,
    falha_tooltip_registrada: bool,
}

fn dados(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = hwnd;
    d.uID = ID_ICONE;
    d
}

/// Copia até 127 unidades UTF-16 + terminador nulo para `szTip`, sem partir pares substitutos.
fn copiar_tooltip(destino: &mut [u16; 128], texto: &str) {
    destino.fill(0);
    let mut pos = 0;
    let limite = destino.len() - 1;
    let mut buf = [0u16; 2];
    for ch in texto.chars() {
        let unidades = ch.encode_utf16(&mut buf);
        if pos + unidades.len() > limite {
            break;
        }
        destino[pos..pos + unidades.len()].copy_from_slice(unidades);
        pos += unidades.len();
    }
}

/// Ícone embutido no exe (ID 1/2/3) no tamanho pequeno do sistema; cai no ícone genérico se faltar.
/// O booleano indica se o handle é próprio e precisa ser destruído com `DestroyIcon`.
fn carregar_icone(recurso_id: usize) -> (HICON, bool) {
    unsafe {
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let id = recurso_id as *const u16;
        let h = LoadImageW(GetModuleHandleW(null()), id, IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR);
        if h.is_null() {
            crate::log::registrar(&format!("ícone (ID {recurso_id}) não encontrado no exe"));
            return (LoadIconW(null_mut(), IDI_APPLICATION), false);
        }
        (h as HICON, true)
    }
}

fn decidir_recuperacao_tooltip(
    modify_ok: bool,
    recriar: impl FnOnce() -> bool,
    ja_logou_falha: &mut bool,
) -> bool {
    if modify_ok || recriar() {
        *ja_logou_falha = false;
        return false;
    }
    if *ja_logou_falha {
        return false;
    }
    *ja_logou_falha = true;
    true
}

impl Bandeja {
    pub fn criar_com_icone(hwnd: HWND, icone: Icone) -> Result<Bandeja, String> {
        let recurso_id = recurso_icone(icone);
        let (hicon, icone_custom) = carregar_icone(recurso_id);
        let mut d = dados(hwnd);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_BANDEJA;
        d.hIcon = hicon;
        copiar_tooltip(&mut d.szTip, "Desktop Pets");
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0 {
            if icone_custom && !hicon.is_null() {
                unsafe { DestroyIcon(hicon) };
            }
            return Err("não consegui criar o ícone na bandeja".into());
        }
        Ok(Bandeja {
            hwnd,
            hicon,
            icone_custom,
            recurso_id,
            removido: false,
            falha_tooltip_registrada: false,
        })
    }

    pub fn recriar(&mut self, texto: &str) -> bool {
        let (hicon, icone_custom) = carregar_icone(self.recurso_id);
        let mut d = dados(self.hwnd);
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = WM_BANDEJA;
        d.hIcon = hicon;
        copiar_tooltip(&mut d.szTip, texto);
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0 {
            if icone_custom && !hicon.is_null() {
                unsafe { DestroyIcon(hicon) };
            }
            return false;
        }
        if self.icone_custom && !self.hicon.is_null() {
            unsafe { DestroyIcon(self.hicon) };
        }
        self.hicon = hicon;
        self.icone_custom = icone_custom;
        self.removido = false;
        self.falha_tooltip_registrada = false;
        true
    }

    pub fn atualizar_tooltip(&mut self, texto: &str) {
        let mut d = dados(self.hwnd);
        d.uFlags = NIF_TIP;
        copiar_tooltip(&mut d.szTip, texto);
        let ok = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } != 0;
        let mut ja_logou = self.falha_tooltip_registrada;
        let logar = decidir_recuperacao_tooltip(ok, || self.recriar(texto), &mut ja_logou);
        self.falha_tooltip_registrada = ja_logou;
        if logar {
            crate::log::registrar("não consegui atualizar o tooltip da bandeja");
        }
    }

    pub fn remover(&mut self) {
        if !self.removido {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &dados(self.hwnd)) };
            self.removido = true;
        }
        if self.icone_custom && !self.hicon.is_null() {
            unsafe { DestroyIcon(self.hicon) };
            self.hicon = null_mut();
            self.icone_custom = false;
        }
    }
}

impl Drop for Bandeja {
    fn drop(&mut self) {
        self.remover();
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn tooltip_limita_a_127_unidades_utf16_com_nulo_no_fim() {
        let mut buf = [0u16; 128];
        let longo = "a".repeat(200);
        copiar_tooltip(&mut buf, &longo);
        assert_eq!(buf[127], 0);
        assert_eq!(buf[..127].iter().filter(|&&c| c == b'a' as u16).count(), 127);
    }

    #[test]
    fn tooltip_nao_parte_emoji_na_fronteira() {
        let mut buf = [0u16; 128];
        let texto = format!("{}🔥", "x".repeat(126));
        copiar_tooltip(&mut buf, &texto);
        assert_eq!(buf[126], 0);
        assert_eq!(buf[127], 0);
        let fim = buf.iter().position(|&c| c == 0).unwrap();
        assert!(String::from_utf16(&buf[..fim]).is_ok());
    }

    #[test]
    fn escala_mais_proxima_escolhe_p_m_g_ou_xg() {
        assert_eq!(indice_escala_mais_proxima(0.42), 0);
        assert_eq!(indice_escala_mais_proxima(0.50), 0);
        assert_eq!(indice_escala_mais_proxima(0.5867), 1);
        assert_eq!(indice_escala_mais_proxima(0.80), 2);
        assert_eq!(indice_escala_mais_proxima(1.0), 3);
    }

    #[test]
    fn tooltip_recria_bandeja_quando_modify_falha_e_nao_loga() {
        let mut ja_logou = true;
        let mut recriado = false;
        let deve_logar = decidir_recuperacao_tooltip(
            false,
            || {
                recriado = true;
                true
            },
            &mut ja_logou,
        );
        assert!(recriado);
        assert!(!deve_logar);
        assert!(!ja_logou);
    }

    #[test]
    fn tooltip_loga_apenas_uma_vez_em_falhas_consecutivas_e_reseta_ao_recuperar() {
        let mut ja_logou = false;
        assert!(decidir_recuperacao_tooltip(false, || false, &mut ja_logou));
        assert!(ja_logou);
        assert!(!decidir_recuperacao_tooltip(false, || false, &mut ja_logou));
        assert!(ja_logou);
        assert!(!decidir_recuperacao_tooltip(true, || unreachable!(), &mut ja_logou));
        assert!(!ja_logou);
        assert!(decidir_recuperacao_tooltip(false, || false, &mut ja_logou));
    }

    #[test]
    fn estado_menu_e_icone_suportam_novos_campos() {
        let mut estado = EstadoMenu::default();
        assert!(!estado.iniciar_com_windows);
        assert_eq!(estado.atalho_erro, None);
        estado.iniciar_com_windows = true;
        estado.atalho_erro = Some(1409);
        assert_eq!(Comando::IniciarComWindows, Comando::IniciarComWindows);
        assert_eq!(recurso_icone(Icone::Padrao), 1);
        assert_eq!(recurso_icone(Icone::Bot), 2);
        assert_eq!(recurso_icone(Icone::Orb), 3);
    }
}
