use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use runepulsed::config::{CliOverrides, DaemonConfig};
use runepulsed::state::AppState;
use runepulsed::{event_log, herdr, hook_sock, http, pitui_tap, watcher};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

fn parse_cli() -> CliOverrides {
    let mut cli = CliOverrides::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!(
                    "runepulsed — Live architectural telemetry daemon for Runepulse\n\n\
                     USAGE:\n  runepulsed [OPTIONS]\n\n\
                     OPTIONS:\n\
                       --watch <PATH>             Watch a repository on startup (repeatable; adds to allowed_roots)\n\
                       --root <PATH>              Add an allowed path-jail root (repeatable)\n\
                       --port <PORT>              HTTP/SSE listen port (default: 7742)\n\
                       --bind <IP>                Bind address (default: 127.0.0.1; non-loopback requires bearer_token)\n\
                       --bind-tailscale           Also bind detected Tailscale IPv4 (requires bearer_token)\n\
                       --host <NAME>              Override reported host name\n\
                       --config <PATH>            Path to daemon.toml\n\
                       --event-log <PATH>         Opt-in JSONL flight recorder for all live events\n\
                       --allow-unauthenticated    Permit non-loopback binds without bearer_token\n\
                       -h, --help                 Show this help"
                );
                std::process::exit(0);
            }
            "--watch" => {
                if let Some(p) = args.next() {
                    cli.watch_repos.push(PathBuf::from(p));
                }
            }
            "--root" => {
                if let Some(p) = args.next() {
                    cli.extra_roots.push(PathBuf::from(p));
                }
            }
            "--port" => {
                if let Some(v) = args.next()
                    && let Ok(p) = v.parse::<u16>()
                {
                    cli.port = Some(p);
                }
            }
            "--bind" => {
                if let Some(v) = args.next()
                    && let Ok(ip) = v.parse::<IpAddr>()
                {
                    cli.bind_ips.push(ip);
                }
            }
            "--bind-tailscale" => cli.bind_tailscale = true,
            "--host" => {
                if let Some(h) = args.next() {
                    cli.host_name = Some(h);
                }
            }
            "--config" => {
                if let Some(p) = args.next() {
                    cli.config_path = Some(PathBuf::from(p));
                }
            }
            "--event-log" => {
                if let Some(p) = args.next() {
                    cli.event_log_path = Some(PathBuf::from(p));
                }
            }
            "--allow-unauthenticated" => cli.allow_unauthenticated = true,
            other => {
                eprintln!("unknown option: {other} (run `runepulsed --help`)");
                std::process::exit(2);
            }
        }
    }
    cli
}

#[tokio::main]
async fn main() {
    let cli = parse_cli();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "runepulsed=info".into()),
        )
        .init();

    let cfg = DaemonConfig::load_with_overrides(&cli);
    if cfg.allowed_roots.is_empty() {
        tracing::warn!(
            "allowed_roots is empty — pass `--watch <repo>` or configure `allowed_roots` in ~/.config/runepulse/daemon.toml"
        );
    }
    let bind_addrs = cfg.bind_addrs();
    let startup_watch = cfg.watch_repos.clone();
    let event_log_path = cfg.event_log_path.clone();
    tracing::info!(
        host = %cfg.host_name,
        roots = ?cfg.allowed_roots,
        watch_repos = ?startup_watch,
        addrs = ?bind_addrs,
        auth = cfg.bearer_token.is_some(),
        event_log = ?event_log_path,
        "starting runepulsed"
    );

    let (repo_watch_tx, repo_watch_rx) = mpsc::unbounded_channel();
    let (git_refresh_tx, git_refresh_rx) = mpsc::unbounded_channel();
    let state = AppState::new(cfg, repo_watch_tx, git_refresh_tx);

    if let Some(log_path) = event_log_path {
        event_log::spawn_event_logger(Arc::clone(&state), log_path);
    }

    let hook_sock_path = hook_sock::spawn_hook_socket(Arc::clone(&state));
    watcher::spawn_watcher_and_git_worker(Arc::clone(&state), repo_watch_rx, git_refresh_rx);
    for repo in startup_watch {
        state.promote_repo_if_allowed(&repo).await;
    }
    herdr::spawn_herdr_poller(Arc::clone(&state));
    pitui_tap::spawn_pitui_tap(Arc::clone(&state));

    let state_janitor = Arc::clone(&state);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            tick.tick().await;
            state_janitor.prune_cold_files().await;
        }
    });

    let app = http::build_router(Arc::clone(&state));
    let mut handles = Vec::new();
    for addr in bind_addrs {
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                tracing::info!(%addr, "HTTP/SSE listener bound");
                let router = app.clone();
                handles.push(tokio::spawn(async move {
                    if let Err(e) = axum::serve(listener, router).await {
                        tracing::error!(%addr, error = %e, "server error");
                    }
                }));
            }
            Err(e) => {
                tracing::error!(%addr, error = %e, "failed to bind address");
            }
        }
    }

    if handles.is_empty() {
        tracing::error!("no listener bound; exiting");
        let _ = std::fs::remove_file(&hook_sock_path);
        std::process::exit(1);
    }

    #[cfg(unix)]
    {
        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down runepulsed");
    let _ = std::fs::remove_file(&hook_sock_path);
}
