# Runepulse

**Everyone builds dashboards to watch agents. Runepulse puts your codebase at the center.**


https://github.com/user-attachments/assets/88f086f8-76c7-46e8-b731-3fc8a64314a9



Terminal grids, chat streams, and token dashboards watch the *workers* — once you run 3–6 agents in parallel, scrolling green logs won't tell you when your architecture is rotting. Git worktrees isolate write races, not 800-line monoliths, copy-pasted duplicates, skipped tests, or an agent burning tokens in an `A→B→A` revert loop.

Runepulse flips the axis: your **files and repositories** sit at the center of a GPU-rendered spatial radar built in Rust on [`anomalyco/rune`](https://github.com/anomalyco/rune), while agents appear as live energy beams acting on them. It works from real filesystem + git telemetry across local and remote dev machines (harness-agnostic — Codex, OpenCode, Cursor, Pi, Aider, or any tool-calling agent), surfaces structural drift the moment it happens, and lets you inspect diffs or copy a steering nudge in one keystroke.

![Runepulse orbital radar](docs/preview.png)

## What It Catches Live

Every file touched in a session materializes as a heat-mapped, mass-scaled orb inside its repository's gravity well — cooling and fading naturally as edits age, with **session-delta architectural alarms** (zero LLM calls, zero pre-existing legacy noise):

- **Monolith creep & growth velocity** — Orb area scales with line count; orange ring at `400L+`, double red ring at `800L+`, `↑` on live threshold crossings, and session delta pills.
- **Duplicate code & versioned twins (`≈`)** — FNV-1a sliding-window clone detection and stem-twin matching (`_v2`, `_new`, `_copy`) linked by violet harmonic chords.
- **Thrash & A→B→A oscillation loops (`↺`)** — 3-minute mutation bursts + line-locality clustering + 30-minute content-hash oscillation detection (catches slow models flipping back and forth).
- **Silent code gutting & LLM stubs (`GUT` / `STUB`)** — Flags ≥40% uncompensated file shrinkage (while keeping modularization refactors green) and truncation placeholders (`// ... rest of implementation`).
- **Test sabotage (`SKIP` / `−TST`)** — Catches newly added `.skip` / `#[ignore]` / `@pytest.mark.skip` or ≥30% assertion drops in test files.
- **Hard safety escapes (`ESC`)** — Session-delta spikes in `@ts-ignore`, `as any`, `eslint-disable`, `oxlint-disable`, `unsafe {`, `todo!()`, `# type: ignore` outside tests.
- **Hardcoded credential leaks (`KEY!`)** — High-precision prefix scan (`sk-proj-`, `sk-ant-`, `ghp_`, `AKIA…`, `BEGIN PRIVATE KEY`, literal DB passwords) without ever logging or transmitting the secret.
- **Multi-agent contention (`⚡2`)** — Highlights files mutated by two or more agents simultaneously with converging energy beams.
- **Interactive spatial stage** — Scroll to zoom smoothly around the cursor, drag empty space to pan, grab any repo core to reposition its entire cluster, pull any file orb to reel in clone-bonded twins like a rubber band (`↺ Tidy` resets), click any orb for native GPU `DiffView`/`CodeView`, or press `C` to copy a steering nudge.

## Quick Start

### 1. Prerequisites
- Rust stable toolchain (Edition 2024)
- **Linux:** Vulkan driver + Wayland/X11 dev headers (`pkg-config`, `fontconfig`, `libxkbcommon`, `libwayland`, `libvulkan`), optional `wl-copy` / `xclip` for clipboard
- **macOS:** Xcode Command Line Tools

### 2. Build & Try Demo Mode (No Daemon Required)
```bash
cargo build --release
./target/release/runepulse --demo
```

### 3. Watch Local Repositories Live
Start the daemon (`runepulsed` binds `127.0.0.1:7742` by default):
```bash
./target/release/runepulsed --watch ~/projects/my-app
```
Launch the UI in another terminal:
```bash
./target/release/runepulse
```
Edit or create any file inside `~/projects/my-app` and watch its orb materialize immediately.

## Multi-Host Setup (Tailscale / WireGuard / SSH)

Copy the example configs into `~/.config/runepulse/`:
```bash
mkdir -p ~/.config/runepulse
cp examples/daemon.toml.example ~/.config/runepulse/daemon.toml
cp examples/hosts.toml.example ~/.config/runepulse/hosts.toml
```

On any remote dev machine, set a strong `bearer_token` (or `RUNEPULSE_TOKEN`) and bind your Tailscale/WireGuard IP (non-loopback binds require authentication by default):
```bash
RUNEPULSE_TOKEN="$(openssl rand -hex 24)" runepulsed --bind-tailscale --watch ~/projects/my-app
```

Reference the same token in `~/.config/runepulse/hosts.toml` via `bearer_token_env` (recommended) or `bearer_token`. Press `1`–`9` to switch hosts or `*` for **All** hosts side by side.

## Agent Hooks & Integrations

Runepulse works purely from filesystem watching + git metadata, and gets richer (live agent beacons, beams, bash failure streaks, blocked-input alerts) when paired with hooks:

- **Generic Unix socket (`NDJSON`):** Emit `HookEvent` JSON lines to `$XDG_RUNTIME_DIR/runepulse.sock` (or `/tmp/runepulse-$USER.sock`, override with `RUNEPULSE_SOCK`). See [`hooks/agent-hook.sh`](hooks/agent-hook.sh) for a ready-to-adapt hook script.
- **Editor (`Z`):** Opens the inspected file (or `ssh://<host>/path:line` for remote hosts) using `$RUNEPULSE_EDITOR`, `$RUNEPULSE_ZED_BIN`, `zeditor`, or `zed`.
- **Theme:** Monokai Pro (6 variants × Dark/Light, `V` / `T`), optionally persisted in `~/.config/runepulse/theme.toml`.
- **Systemd user service:** See [`systemd/runepulsed.service`](systemd/runepulsed.service).

## Keyboard Shortcuts

| Keys | Action |
| --- | --- |
| `Scroll` / `+` `-` / `0` | Zoom around cursor · step zoom · reset zoom & dragged repo positions |
| Drag background / repo core / file orb | Pan canvas · drag a repo constellation · pull a file orb & its clone twins (`↺ Tidy` resets) |
| `1`–`9` / `*` | Switch configured host · All hosts |
| `Tab` / `E` / `L` / `A` | Orbit ↔ Agents · Edits only · 400L+ only · All |
| `W` / `M` / `Space` / `B` | Away Spotlight · mark caught up · freeze feed · jump to blocked agent |
| `F` / `[` `]` / `D` | Split ↔ Full inspector · prev/next file · cycle diff base |
| `Z` / `H` / `C` | Open in Editor · focus terminal · copy steering Nudge |
| `V` / `T` / `?` / `Esc` | Monokai variant · Dark/Light · guide · close/clear |

## Architecture

- [`crates/pulse-protocol`](crates/pulse-protocol) — Shared wire types (`SnapshotResponse`, `StreamEvent`, `FileSignals`, `HookEvent`).
- [`crates/runepulsed`](crates/runepulsed) — Lightweight per-host Rust daemon (PathJail, secret redaction, `notify` watcher, git diff/stats, clone & signal detector, SSE + HTTP API).
- [`crates/pulse-ui`](crates/pulse-ui) — GPU-rendered UI on `anomalyco/rune` (custom WGSL shaders, orbital physics packing, `Canvas` zoom/pan, native `DiffView`/`CodeView`/`Tree`).
- [`bin/runepulse`](bin/runepulse) — Desktop binary entry point.

## Security

See [`SECURITY.md`](SECURITY.md) for the `PathJail`, secret redaction denylist, loopback-only bind defaults, and bearer-token auth model.

## License

[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-red.svg)](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)

Licensed under the **MIT + No Capture License (`MITNC-1.1`)** — see [`LICENSE`](LICENSE) for full terms.
