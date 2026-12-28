use std::path::PathBuf;
use std::process::Command;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_desktop-pets")
}

fn demo_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("demo")
        .join(name)
}

#[test]
fn cli_version_prints_package_name_and_version() {
    let out = Command::new(bin_path()).arg("--version").output().expect("run --version");
    assert!(out.status.success(), "status={:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("desktop-pets") && stdout.contains(env!("CARGO_PKG_VERSION")),
        "unexpected stdout: {stdout}"
    );
}

#[test]
fn demo_mascots_pass_cli_validator_with_zero_warnings() {
    for name in ["demo-bot", "demo-orb"] {
        let dir = demo_dir(name);
        let out = Command::new(bin_path())
            .args(["validate-pet", "--json"])
            .arg(&dir)
            .output()
            .expect("run validate-pet");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name} failed: stdout={stdout} stderr={stderr}");
        let json: serde_json::Value = serde_json::from_str(&stdout).expect("valid json report");
        assert_eq!(json["valido"], true, "{name}: {json}");
        assert_eq!(json["versao"], 2, "{name}: {json}");
        assert_eq!(json["erros"].as_array().unwrap().len(), 0, "{name}: {json}");
        assert_eq!(json["avisos"].as_array().unwrap().len(), 0, "{name}: {json}");
    }
}
