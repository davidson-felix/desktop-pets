//! Segue o tema claro/escuro do Windows (Configurações > Cores > Escolher seu modo).
use crate::sistema::w;
use std::ffi::c_void;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

/// Verdadeiro quando o Windows está no modo escuro (chave ausente ou ilegível = claro, o padrão do sistema).
pub fn escuro_do_sistema() -> bool {
    let caminho = w("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let nome = w("AppsUseLightTheme");
    let mut valor: u32 = 1;
    let mut tam = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            caminho.as_ptr(),
            nome.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            &mut valor as *mut u32 as *mut c_void,
            &mut tam,
        )
    };
    ok == 0 && valor == 0
}
