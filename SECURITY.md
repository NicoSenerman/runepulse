# Security Policy

## Threat Model & Built-in Guardrails

`runepulsed` reads local source files and git metadata so `runepulse` can render live architectural telemetry and diffs. To keep that safe:

- **Loopback-only by default:** `runepulsed` binds `127.0.0.1:7742` unless explicitly configured otherwise. Non-loopback binds without `bearer_token` (or `RUNEPULSE_TOKEN`) are skipped at startup and safely fall back to `127.0.0.1`, and token validation uses constant-time comparison.
- **Strict `PathJail`:** Every file read, git lookup, tree listing, and hook path is canonicalized and checked against `allowed_roots`. Root (`/`, `/tmp`, `/private/tmp`, `/etc`, `/var`, `/usr`, `/proc`, `/sys`, `/root`, and `$HOME`) are rejected as jail roots, and file reads open with `O_NOFOLLOW` to prevent symlink escapes.
- **Automatic secret redaction:** Files matching `.env*`, `.envrc`, `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.tfstate`, `*.tfvars`, `.ssh/`, `.gnupg/`, `.aws/`, `.kube/`, `.docker/`, `auth.json`, `credentials.json`, and non-code `*secret*`/`*token*`/`*credential*` filenames are redacted (`🔒`) — contents and line counts are never served.
- **In-code credential leak alarm (`KEY!`):** High-precision prefix detection flags newly introduced hardcoded API keys, private keys, or database passwords in source files without ever transmitting or logging the secret string itself.
- **Hook socket permissions:** Local agent hooks connect over a `0600` Unix domain socket (`$XDG_RUNTIME_DIR/runepulse.sock` or `/tmp/runepulse-$USER.sock`); no unauthenticated HTTP hook endpoint is exposed.

## Reporting a Vulnerability

Please open a private security advisory on GitHub or contact the maintainer directly with reproduction steps. Do not open public issues for unpatched security vulnerabilities.
