#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod atlas;
mod bandeja;
mod catalogo;
mod config;
mod efeitos;
mod especial;
mod eventos;
mod flyout;
mod galeria;
mod gesto;
mod importar;
mod janela;
mod log;
mod movimento;
mod selo;
mod sistema;
mod tema;
#[cfg(test)]
mod teste_util;
mod validar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AcaoCli {
    Normal,
    ValidatePet,
    Version,
    Help,
    ClearCache,
}

fn interpretar_cli(args: &[String]) -> AcaoCli {
    match args.get(1).map(String::as_str) {
        Some("validate-pet") => AcaoCli::ValidatePet,
        Some("--version" | "-V") => AcaoCli::Version,
        Some("--help" | "-h") => AcaoCli::Help,
        Some("--clear-cache") => AcaoCli::ClearCache,
        _ => AcaoCli::Normal,
    }
}

fn limpar_pasta_cache(pasta: &std::path::Path) -> Result<bool, String> {
    match std::fs::remove_dir_all(pasta) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("remover {}: {e}", pasta.display())),
    }
}

fn limpar_caches(c: &app::Caminhos) -> Result<usize, String> {
    let mut removidas = 0usize;
    for pasta in [&c.cache_atlas, &c.miniaturas] {
        if limpar_pasta_cache(pasta)? {
            removidas += 1;
        }
    }
    Ok(removidas)
}

fn imprimir_ajuda() {
    println!(
        "desktop-pets {}\n\nUsage:\n  desktop-pets [option]\n\nOptions:\n  --version, -V       Show installed version\n  --help, -h          Show this help message\n  --clear-cache       Clear atlas and thumbnail caches (~/.desktop-pets)\n  validate-pet <dir>  Validate an entity package",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match interpretar_cli(&args) {
        AcaoCli::ValidatePet => {
            sistema::anexar_console_pai();
            std::process::exit(validar::executar_cli(&args[2..]));
        }
        AcaoCli::Version => {
            sistema::anexar_console_pai();
            println!("desktop-pets {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        AcaoCli::Help => {
            sistema::anexar_console_pai();
            imprimir_ajuda();
            return;
        }
        AcaoCli::ClearCache => {
            sistema::anexar_console_pai();
            let codigo = match app::Caminhos::do_usuario().and_then(|c| limpar_caches(&c)) {
                Ok(n) => {
                    println!("Cache limpo ({n} pasta(s) removida(s)).");
                    0
                }
                Err(e) => {
                    eprintln!("Erro ao limpar cache: {e}");
                    1
                }
            };
            std::process::exit(codigo);
        }
        AcaoCli::Normal => {}
    }
    sistema::ativar_dpi();
    let resultado = app::Caminhos::do_usuario().and_then(|c| {
        log::iniciar(c.log.clone());
        if !sistema::instancia_unica() {
            let _ = sistema::focar_instancia_existente();
            return Ok(None);
        }
        app::App::iniciar(c).map(Some)
    });
    match resultado {
        Ok(Some(app)) => app.rodar(),
        Ok(None) => {}
        Err(e) => {
            log::registrar(&e);
            sistema::mensagem_erro(&e);
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::teste_util::pasta_temp;

    #[test]
    fn cli_reconhece_flags_esperadas() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe"])), AcaoCli::Normal);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "--version"])), AcaoCli::Version);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "-V"])), AcaoCli::Version);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "--help"])), AcaoCli::Help);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "-h"])), AcaoCli::Help);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "--clear-cache"])), AcaoCli::ClearCache);
        assert_eq!(interpretar_cli(&s(&["desktop-pets.exe", "validate-pet", "x"])), AcaoCli::ValidatePet);
    }

    #[test]
    fn clear_cache_remove_cache_atlas_e_miniaturas_e_ignora_ausentes() {
        let raiz = pasta_temp("cli-clear-cache");
        let caminhos = app::Caminhos {
            pets: raiz.join("pets"),
            eventos: raiz.join("events"),
            config: raiz.join("config.json"),
            log: raiz.join("log.txt"),
            miniaturas: raiz.join("miniaturas"),
            cache_atlas: raiz.join("cache-atlas"),
        };
        std::fs::create_dir_all(&caminhos.cache_atlas).unwrap();
        std::fs::write(caminhos.cache_atlas.join("a.webp"), b"x").unwrap();
        std::fs::create_dir_all(&caminhos.miniaturas).unwrap();
        std::fs::write(caminhos.miniaturas.join("b.png"), b"y").unwrap();

        assert_eq!(limpar_caches(&caminhos).unwrap(), 2);
        assert!(!caminhos.cache_atlas.exists());
        assert!(!caminhos.miniaturas.exists());
        assert_eq!(limpar_caches(&caminhos).unwrap(), 0);
    }
}
