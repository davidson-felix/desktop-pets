use std::path::PathBuf;

/// Exclusive temporary directory per test and process, recreated empty.
pub fn pasta_temp(nome: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("desktop-pets-test-{}-{}", nome, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("create temp directory");
    p
}
