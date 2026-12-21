use std::sync::Arc;

use pulse_protocol::{
    FileInspectResponse, HealthResponse, HookEvent, PulseAction, SnapshotResponse, StreamEvent,
    TreeResponse,
};
use runepulsed::config::DaemonConfig;
use runepulsed::hook_sock::ingest_hook_event;
use runepulsed::http::build_router;
use runepulsed::state::AppState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

async fn http_get(addr: std::net::SocketAddr, path: &str, token: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Connection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    (status, body.to_string())
}

#[tokio::test]
async fn http_endpoints_auth_hook_and_timeline_stream_work() {
    let base = std::env::temp_dir().join(format!("runepulse-int-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("demo-repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let file_path = repo.join("src/app.rs");
    std::fs::write(&file_path, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();

    let cfg = DaemonConfig {
        host_name: "test-host".into(),
        allowed_roots: vec![base.clone()],
        bearer_token: Some("secret-tok".into()),
        ..DaemonConfig::default()
    };
    let (watch_tx, _watch_rx) = mpsc::unbounded_channel();
    let (git_tx, _git_rx) = mpsc::unbounded_channel();
    let state = AppState::new(cfg, watch_tx, git_tx);

    let mut sse_rx = state.subscribe_events();

    // Ingest a file edit hook and a bash event hook
    ingest_hook_event(
        &state,
        HookEvent {
            ts_ms: None,
            terminal_id: Some("term-1".into()),
            pane_id: None,
            session_id: None,
            parent_session: None,
            subagent_id: None,
            harness: Some("pi".into()),
            agent_label: Some("pi / 1".into()),
            action: PulseAction::Edit,
            path: Some(file_path.to_string_lossy().into_owned()),
            line_start: Some(2),
            line_end: Some(2),
            exit_code: None,
            output_tail: None,
            summary: Some("edit app.rs".into()),
            phase: None,
        },
    )
    .await;

    ingest_hook_event(
        &state,
        HookEvent {
            ts_ms: None,
            terminal_id: Some("term-1".into()),
            pane_id: None,
            session_id: None,
            parent_session: None,
            subagent_id: None,
            harness: Some("pi".into()),
            agent_label: Some("pi / 1".into()),
            action: PulseAction::BashOk,
            path: None,
            line_start: None,
            line_end: None,
            exit_code: Some(0),
            output_tail: Some("ok".into()),
            summary: Some("cargo test (exit 0)".into()),
            phase: None,
        },
    )
    .await;

    // Verify TimelinePulse was broadcast for bash event
    let mut saw_timeline = false;
    while let Ok(ev) = sse_rx.try_recv() {
        if matches!(ev, StreamEvent::TimelinePulse { .. }) {
            saw_timeline = true;
        }
    }
    assert!(
        saw_timeline,
        "expected TimelinePulse broadcast for bash event"
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(Arc::clone(&state));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // /health is public
    let (code, body) = http_get(addr, "/health", None).await;
    assert_eq!(code, 200);
    let health: HealthResponse = serde_json::from_str(&body).unwrap();
    assert_eq!(health.host, "test-host");
    assert_eq!(health.active_agents, 1);

    // /snapshot requires bearer token
    let (unauth, _) = http_get(addr, "/snapshot", None).await;
    assert_eq!(unauth, 401);

    let (ok, snap_body) = http_get(addr, "/snapshot", Some("secret-tok")).await;
    assert_eq!(ok, 200);
    let snap: SnapshotResponse = serde_json::from_str(&snap_body).unwrap();
    assert_eq!(snap.files.len(), 1);
    assert_eq!(snap.files[0].line_count, Some(3));

    // /file returns content and language
    let file_q = format!("/file?path={}", file_path.to_string_lossy());
    let (fcode, fbody) = http_get(addr, &file_q, Some("secret-tok")).await;
    assert_eq!(fcode, 200);
    let finsp: FileInspectResponse = serde_json::from_str(&fbody).unwrap();
    assert_eq!(finsp.language.as_deref(), Some("rust"));
    assert!(finsp.content.unwrap().contains("println!"));

    // /tree returns repo entries
    let tree_q = format!("/tree?path={}", repo.to_string_lossy());
    let (tcode, tbody) = http_get(addr, &tree_q, Some("secret-tok")).await;
    assert_eq!(tcode, 200);
    let tree: TreeResponse = serde_json::from_str(&tbody).unwrap();
    assert!(tree.entries.iter().any(|e| e.name == "app.rs"));

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn line_count_reconciles_across_bulk_burst_clean_git_stats_and_inspect() {
    use runepulsed::inspect::inspect_file;
    use runepulsed::state::FilePulseInput;
    use std::collections::HashMap;

    let base =
        std::env::temp_dir().join(format!("runepulse-reconcile-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("demo-repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("src")).unwrap();

    let untouched = repo.join("src/agent.ts");
    let touched = repo.join("src/worker.ts");
    let bulk_only = repo.join("src/other.ts");
    std::fs::write(&untouched, "a\n".repeat(100)).unwrap();
    std::fs::write(&touched, "b\n".repeat(80)).unwrap();
    std::fs::write(&bulk_only, "c\n".repeat(20)).unwrap();

    let cfg = DaemonConfig {
        host_name: "test-host".into(),
        allowed_roots: vec![base.clone()],
        ..DaemonConfig::default()
    };
    let (watch_tx, _watch_rx) = mpsc::unbounded_channel();
    let (git_tx, mut git_rx) = mpsc::unbounded_channel();
    let state = AppState::new(cfg, watch_tx, git_tx);

    // 1. Seed untouched file via Layer-3 FS event (100L) and touched file via agent hook (80L)
    state
        .record_file_pulse(FilePulseInput {
            raw_path: untouched.to_str().unwrap(),
            action: PulseAction::Create,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "fs create".into(),
            from_hook: false,
        })
        .await;
    state
        .record_file_pulse(FilePulseInput {
            raw_path: touched.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("pi / 1".into()),
            subagent_id: None,
            line_start: Some(1),
            line_end: Some(1),
            summary: "edit worker.ts".into(),
            from_hook: true,
        })
        .await;

    // 2. Simulate git merge shrinking both files while making the repo clean
    std::fs::write(&untouched, "a\n".repeat(40)).unwrap();
    std::fs::write(&touched, "b\n".repeat(50)).unwrap();

    // Bulk burst should NOT fabricate a new orb for `bulk_only`, and should queue git refresh
    let mut sse_rx = state.subscribe_events();
    let mut bulk_paths = vec![untouched.clone(), bulk_only.clone()];
    for i in 0..10 {
        bulk_paths.push(repo.join(format!("src/extra-{i}.ts")));
    }
    state.record_bulk_fs_burst(&repo, bulk_paths).await;
    let mut saw_bulk = false;
    while let Ok(ev) = sse_rx.try_recv() {
        if matches!(ev, StreamEvent::BulkPulse { file_count: 12, .. }) {
            saw_bulk = true;
        }
    }
    assert!(saw_bulk, "expected BulkPulse for repo burst");
    assert!(git_rx.try_recv().is_ok(), "expected git refresh queued");

    let snap_before_git = state.snapshot().await;
    assert_eq!(
        snap_before_git.files.len(),
        2,
        "bulk burst must not fabricate orbs for untouched files"
    );

    // 3. apply_git_stats with empty dirty map (clean repo) must recount all tracked files
    let canon_repo = std::fs::canonicalize(&repo).unwrap();
    state
        .apply_git_stats(&canon_repo, Some("development".into()), HashMap::new())
        .await;

    let snap = state.snapshot().await;
    let u_node = snap
        .files
        .iter()
        .find(|f| f.filename == "agent.ts")
        .unwrap();
    let t_node = snap
        .files
        .iter()
        .find(|f| f.filename == "worker.ts")
        .unwrap();
    assert_eq!(u_node.line_count, Some(40));
    assert_eq!(
        u_node.baseline_line_count,
        Some(40),
        "clean untouched file should reset baseline on branch switch"
    );
    assert_eq!(t_node.line_count, Some(50));
    assert_eq!(
        t_node.baseline_line_count,
        Some(80),
        "agent-touched file must preserve session baseline"
    );

    // 4. Direct disk shrink + inspect_file must self-heal daemon FileNode.line_count
    std::fs::write(&untouched, "a\n".repeat(25)).unwrap();
    let resp = inspect_file(&state, untouched.to_str().unwrap(), None)
        .await
        .unwrap();
    assert_eq!(resp.content.as_deref().unwrap().lines().count(), 25);
    let snap_after_inspect = state.snapshot().await;
    let u_after = snap_after_inspect
        .files
        .iter()
        .find(|f| f.filename == "agent.ts")
        .unwrap();
    assert_eq!(u_after.line_count, Some(25));

    let _ = std::fs::remove_dir_all(&base);
}
