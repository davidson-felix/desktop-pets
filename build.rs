fn main() {
    println!("cargo:rerun-if-changed=res");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "1".into());
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".into());
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
    let full = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| format!("{major}.{minor}.{patch}"));
    let macros = [
        format!("VER_MAJOR={major}"),
        format!("VER_MINOR={minor}"),
        format!("VER_PATCH={patch}"),
        format!("VER_FULL={full}"),
    ];
    let refs: Vec<&str> = macros.iter().map(String::as_str).collect();
    embed_resource::compile("res/icones.rc", &refs).manifest_required().unwrap();
}
