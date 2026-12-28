# Desktop Pets

[![CI](https://github.com/davidson-felix/desktop-pets/actions/workflows/ci.yml/badge.svg)](https://github.com/davidson-felix/desktop-pets/actions/workflows/ci.yml)
![License: MIT](https://img.shields.io/badge/license-MIT-4b5563?style=flat-square)
![Rust 2021](https://img.shields.io/badge/rust-2021-374151?style=flat-square)
![Platform: Windows Win32](https://img.shields.io/badge/platform-Windows%20Win32-1f2937?style=flat-square)

A lightweight, pure Rust and Win32 layered-window desktop overlay engine. It renders animated sprite entities directly on the Windows desktop with PerMonitorV2 DPI scaling, 360-degree cursor tracking, active window-border roaming, event-driven status badges, a system tray flyout, and a safe package importer and validator — with zero Electron, Tauri, or browser runtime overhead.

The optimized release binary compiles to roughly **1.04 MB** (`1,092,608` bytes) using `opt-level = "s"`, LTO, single codegen unit, symbol stripping, and `panic = "abort"`.

![Original procedural geometric demo entities: demo-bot idle and wave, demo-orb idle and celebrate](docs/screenshots/demo-preview.png)

## Original Demo Assets Notice

This repository ships **only** 100% original, procedurally generated geometric demo assets (`demo-bot` and `demo-orb` under `assets/demo/`) plus three minimal geometric tray icons (`res/*.ico`). No third-party copyrighted sprites, characters, audio, fonts, logos, or trademarks are included.

## Highlights

- **Pure Win32 Layered Windows:** Uses `windows-sys` (`0.61.2`) directly with `UpdateLayeredWindow` for per-pixel alpha compositing, drag interaction, and optional click-through mode.
- **PerMonitorV2 DPI & Multi-Monitor Aware:** Tracks monitor geometry, DPI scale factors, and active window top edges to keep overlays crisp and properly bounded.
- **v2 Sprite Atlas Format:** Loads lossless WebP or PNG sprite sheets with cached sliced frames and thumbnail generation.
- **Extensible Per-Entity Animations:** Supports declarative `behaviorProfile` and `celebration` definitions inside each entity's `pet.json`, plus generic gestures, roaming modes (ground walk or aerial hover), particle effects, and speech balloons.
- **Safe Import & Validation CLI:** Built-in `validate-pet` command and archive importer enforcing Zip-Slip traversal protection and PNG/WebP decompression dimension limits.
- **Tiny Local Footprint:** Runtime data lives cleanly under `~/.desktop-pets/` (`pets/`, `events/`, `config.json`, `log.txt`, `miniaturas/`, `cache-atlas/`).

## Architecture

```text
+------------------------------------------------------------------------+
|                        main.rs (CLI & Bootstrap)                       |
|   --version | --help | --clear-cache | validate-pet | PerMonitorV2 DPI |
+-----------------------------------+------------------------------------+
                                    |
                                    v
+------------------------------------------------------------------------+
|                     app.rs (Core Loop & Coordinator)                   |
|        Single-instance mutex, monitor bounds, ~/.desktop-pets/       |
+----+----------------------+----------------------+---------------------+
     |                      |                      |
     v                      v                      v
+-------------+    +------------------+    +-----------------------------+
|  Rendering  |    | Animation & UX   |    |    Catalog, I/O & Safety    |
|  janela.rs  |    | movimento.rs     |    | catalogo.rs  (categories)   |
|  atlas.rs   |    | gesto.rs         |    | config.rs    (config.json)  |
|  efeitos.rs |    | especial.rs      |    | importar.rs  (Zip-Slip)     |
|  selo.rs    |    | bandeja.rs       |    | validar.rs   (validate-pet) |
|  tema.rs    |    | flyout.rs        |    | eventos.rs   (events/)      |
|             |    | galeria.rs       |    | sistema.rs / log.rs         |
+-------------+    +------------------+    +-----------------------------+
```

### Module Overview

| Area | Modules | Responsibility |
| --- | --- | --- |
| Entry & Loop | `src/main.rs`, `src/app.rs` | CLI dispatch, single-instance bootstrap, frame loop, path resolution |
| Windowing & Assets | `src/janela.rs`, `src/atlas.rs`, `src/tema.rs` | Win32 layered windows, hit-testing, v2 atlas slicing, PNG/WebP cache |
| Motion & Behaviors | `src/movimento.rs`, `src/gesto.rs`, `src/especial.rs` | Physics, window-edge clamping, 360-degree tracking, gestures, celebrations |
| Effects & Events | `src/efeitos.rs`, `src/selo.rs`, `src/eventos.rs` | Procedural particles, status badges, speech balloons, event watcher |
| Shell UI | `src/bandeja.rs`, `src/flyout.rs`, `src/galeria.rs` | System tray icon/menu, quick-action flyout, package gallery |
| Catalog & Config | `src/catalogo.rs`, `src/config.rs` | Categories (`All`, `Geometric`, `Robots`, `Minimal`, `Abstract`, `Custom`) and preferences |
| Safety & System | `src/importar.rs`, `src/validar.rs`, `src/sistema.rs`, `src/log.rs` | Safe archive import, package validator, DPI/mutex/startup helpers, logs |

## Demo Entities & Extensible Animation System

Each entity lives in its own folder under `~/.desktop-pets/pets/<id>/` (or `assets/demo/<id>/` in this repository) and uses the v2 sprite atlas layout described by `pet.json`.

| Entity | Category | Motion Mode | Gestures | Celebration Sheet | Balloon |
| --- | --- | --- | --- | --- | --- |
| `demo-bot` | `robots` | `andar` (ground walk) | `pular`, `girar`, `espreguicar` | `celebration.webp` (1536x208, 8 frames, 12 fps) | `BOOP!` |
| `demo-orb` | `geometric` | `voar` (hover) | `aura`, `girar`, `espreguicar` | `celebration.webp` (1536x208, 8 frames, 12 fps) | `PING!` |

Example `pet.json` schema (`assets/demo/demo-bot/pet.json`):

```json
{
  "id": "demo-bot",
  "displayName": "Demo Bot",
  "category": "robots",
  "spriteVersionNumber": 2,
  "spritesheetPath": "spritesheet.webp",
  "celebration": {
    "spritesheetPath": "celebration.webp",
    "frames": 8,
    "fps": 12,
    "line": "BOOP!"
  },
  "behaviorProfile": {
    "estilo": "andar",
    "gestos": ["pular", "girar", "espreguicar"],
    "velocidade": 1.0,
    "altura_pulo": 26.0,
    "frequencia_gesto": 1.1,
    "fala": "BOOP!"
  }
}
```

Engine-specific metadata extensions are also supported under the `"engine"` key, while preserving `"celebration"` and `"behaviorProfile"` aliases.

## Build & Test

### Prerequisites

- Windows 10 or Windows 11
- Rust toolchain (edition 2021; verified with `rustc 1.100.1` / `cargo 1.100.1`)
- MSVC Build Tools (for linking Win32 resources via `embed-resource`)

### Commands

```powershell
# Type-check and lint all targets
cargo check --locked --all-targets
cargo clippy --locked --all-targets

# Run the full test suite (headless-safe: 243 unit + 2 integration tests)
cargo test --locked

# Build the optimized release executable (~1.04 MB)
cargo build --locked --release
```

### CLI Usage

```powershell
# Print package name and version
.\target\release\desktop-pets.exe --version

# Print usage and options
.\target\release\desktop-pets.exe --help

# Validate a sprite package and output JSON report
.\target\release\desktop-pets.exe validate-pet --json assets/demo/demo-bot
.\target\release\desktop-pets.exe validate-pet --json assets/demo/demo-orb

# Clear atlas and thumbnail caches under ~/.desktop-pets/
.\target\release\desktop-pets.exe --clear-cache
```

To try the demo entities interactively, copy `assets/demo/demo-bot` and `assets/demo/demo-orb` into `~/.desktop-pets/pets/` and launch `target/release/desktop-pets.exe`.

## Verification Status

Current clean-room suite results:

- `cargo test --locked`: **243 unit tests passed** + **2 integration tests passed** (**245 total**, 0 failed, 0 ignored)
- `cargo check --locked --all-targets`: passed with 0 warnings
- `cargo clippy --locked --all-targets`: passed (pre-existing style lints remain non-fatal in CI)
- `cargo build --locked --release`: passed (`1,092,608` bytes)

## Governance & Compliance

- **License:** MIT — see [`LICENSE`](LICENSE).
- **Third-Party Notices:** Complete inventory of all 62 external crates (100% permissive; 0 GPL/AGPL/LGPL/MPL/SSPL) — see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
- **Security Reporting:** Report vulnerabilities exclusively through GitHub Private Vulnerability Reporting — see [`SECURITY.md`](SECURITY.md).
- **CI & Dependency Hygiene:** GitHub Actions runs parallel `check`, `test`, and `build` jobs on `windows-latest` with least-privilege `contents: read` permissions; Dependabot checks `cargo` and `github-actions` weekly.
- **Asset Cleanliness:** Only original geometric demo assets and clean-room code are stored in this repository. External personal packages, caches, and private workflows are strictly excluded.
