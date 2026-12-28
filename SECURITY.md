# Security Policy

## Supported Versions

Only the latest release on the `main` branch receives security updates.

| Version | Supported          |
| ------- | ------------------ |
| 1.0.x   | :white_check_mark: |
| < 1.0   | :x:                |

## Reporting a Vulnerability

Please report security vulnerabilities exclusively through **GitHub Private Vulnerability Reporting**:

1. Open the repository on GitHub.
2. Go to the **Security** tab.
3. Click **Report a vulnerability** (Private Vulnerability Reporting).
4. Provide a clear description, affected component or version, steps to reproduce, and potential impact.

Please **do not** open public issues, pull requests, or discussions for suspected security vulnerabilities.

## Response Expectations

- Initial acknowledgment: best effort within **5 business days**.
- Triage and remediation plan: communicated directly inside the private security advisory thread.
- Coordinated disclosure: a fix and advisory summary are published after a patch is verified.

## Security Design Scope

Areas of particular security interest include:

- Archive import and extraction (`src/importar.rs`): Zip-Slip path traversal, symlink handling, and decompression-bomb limits.
- Package validation (`src/validar.rs`): image dimension bounds, malformed PNG/WebP inputs, and JSON parsing.
- Win32 surface boundaries (`src/janela.rs`, `src/sistema.rs`): single-instance mutex handling, registry startup key scope, and local file paths under `~/.desktop-pets`.
