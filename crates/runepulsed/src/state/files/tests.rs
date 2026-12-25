use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pulse_protocol::PulseAction;

use crate::config::DaemonConfig;
use crate::git::GitFileStat;

use super::super::{AppState, now_ms};
use super::FilePulseInput;

fn test_state(root: &Path) -> Arc<AppState> {
    let cfg = DaemonConfig {
        allowed_roots: vec![root.to_path_buf()],
        ..DaemonConfig::default()
    };
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (gtx, _grx) = tokio::sync::mpsc::unbounded_channel();
    AppState::new(cfg, tx, gtx)
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_tempdir(tag: &str) -> TempDirGuard {
    let p = std::env::temp_dir().join(format!(
        "runepulse-test-{tag}-{}-{}",
        std::process::id(),
        now_ms()
    ));
    fs::create_dir_all(&p).unwrap();
    TempDirGuard(p)
}

fn make_lines(n: usize, prefix: &str) -> String {
    (0..n)
        .map(|i| format!("export const {prefix}_{i} = {i};\n"))
        .collect()
}

#[tokio::test]
async fn vertical_module_split_clears_gut_alarm_and_avoids_fake_del_or_new() {
    let dir = make_tempdir("gut-split");
    let repo = dir.0.join("app");
    let parts = repo.join("parts");
    fs::create_dir_all(&parts).unwrap();
    fs::create_dir(repo.join(".git")).unwrap();

    let main_file = repo.join("ClientList.tsx");
    fs::write(&main_file, make_lines(1000, "old")).unwrap();

    let state = test_state(&dir.0);

    // 1. Seed existing 1000L file baseline via initial Edit
    state
        .record_file_pulse(FilePulseInput {
            raw_path: main_file.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "edit".into(),
            from_hook: false,
        })
        .await;

    // 2. Atomic rename shrinks ClientList.tsx 1000L -> 350L (emits Create from FS watcher!)
    fs::write(&main_file, make_lines(350, "slim")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: main_file.to_str().unwrap(),
            action: PulseAction::Create,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "create".into(),
            from_hook: false,
        })
        .await;

    let snap1 = state.snapshot().await;
    let main_node1 = snap1
        .files
        .iter()
        .find(|f| f.filename == "ClientList.tsx")
        .unwrap();
    assert_eq!(
        main_node1.last_action,
        PulseAction::Edit,
        "atomic Create on tracked 1000L file must normalize to Edit, not NEW"
    );
    assert_eq!(
        main_node1.signals.gutted_pct, 65,
        "temporarily uncompensated before sibling modules appear"
    );

    // 3. Agent writes 2 extracted sibling modules (+700L total) via Layer-3 FS Create
    let part_a = parts.join("ClientListItems.tsx");
    let part_b = parts.join("ClientListFilters.tsx");
    fs::write(&part_a, make_lines(400, "items")).unwrap();
    fs::write(&part_b, make_lines(300, "filters")).unwrap();

    for p in [&part_a, &part_b] {
        state
            .record_file_pulse(FilePulseInput {
                raw_path: p.to_str().unwrap(),
                action: PulseAction::Create,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "create".into(),
                from_hook: false,
            })
            .await;
    }

    let snap2 = state.snapshot().await;
    let part_a_node = snap2
        .files
        .iter()
        .find(|f| f.filename == "ClientListItems.tsx")
        .unwrap();
    assert_eq!(
        part_a_node.baseline_line_count,
        Some(0),
        "brand-new created module must have baseline 0, not post-write 400"
    );
    let main_node2 = snap2
        .files
        .iter()
        .find(|f| f.filename == "ClientList.tsx")
        .unwrap();
    assert_eq!(
        main_node2.signals.gutted_pct, 0,
        "creating +700L sibling modules must automatically clear GUT alarm on ClientList.tsx"
    );

    // 4. Spurious FS Delete on live part_a (atomic rename) must normalize to Edit, not DEL
    state
        .record_file_pulse(FilePulseInput {
            raw_path: part_a.to_str().unwrap(),
            action: PulseAction::Delete,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "delete".into(),
            from_hook: false,
        })
        .await;

    let snap3 = state.snapshot().await;
    let part_a_after = snap3
        .files
        .iter()
        .find(|f| f.filename == "ClientListItems.tsx")
        .unwrap();
    assert!(!part_a_after.deleted);
    assert_eq!(part_a_after.last_action, PulseAction::Create);
    assert_eq!(part_a_after.line_count, Some(400));

    // Spurious FS Delete on an existing tracked file (ClientList.tsx) normalizes to Edit
    state
        .record_file_pulse(FilePulseInput {
            raw_path: main_file.to_str().unwrap(),
            action: PulseAction::Delete,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "delete".into(),
            from_hook: false,
        })
        .await;
    let snap3b = state.snapshot().await;
    let main_after_del = snap3b
        .files
        .iter()
        .find(|f| f.filename == "ClientList.tsx")
        .unwrap();
    assert!(!main_after_del.deleted);
    assert_eq!(main_after_del.last_action, PulseAction::Edit);

    // 5. Git stats marking untracked file that was first seen as Edit reconciles baseline to 0
    let part_c = parts.join("ClientListModals.tsx");
    fs::write(&part_c, make_lines(180, "modals")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: part_c.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "edit".into(),
            from_hook: false,
        })
        .await;
    let mut stats = HashMap::new();
    stats.insert(
        "parts/ClientListModals.tsx".to_string(),
        GitFileStat {
            status: "??".into(),
            added: 180,
            removed: 0,
        },
    );
    let canon_repo = fs::canonicalize(&repo).unwrap();
    state
        .apply_git_stats(&canon_repo, Some("main".into()), stats)
        .await;
    let snap4 = state.snapshot().await;
    let part_c_node = snap4
        .files
        .iter()
        .find(|f| f.filename == "ClientListModals.tsx")
        .unwrap();
    assert_eq!(part_c_node.baseline_line_count, Some(0));
}

#[tokio::test]
async fn git_stats_upserts_healed_gut_suppresses_noop_and_resets_signals_on_commit() {
    use pulse_protocol::StreamEvent;

    let dir = make_tempdir("split-wire");
    let repo = dir.0.join("split-wire");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let monolith = repo.join("batch_jobs.ts");
    let sibling = repo.join("crud.ts");
    fs::write(&monolith, make_lines(1000, "monolith")).unwrap();

    let state = test_state(&dir.0);
    let mut rx = state.subscribe_events();

    // Seed monolith baseline at 1000L, then shrink to 30L (triggers GUT)
    state
        .record_file_pulse(FilePulseInput {
            raw_path: monolith.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "seed".into(),
            from_hook: true,
        })
        .await;
    fs::write(&monolith, make_lines(30, "barrel")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: monolith.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "shrink".into(),
            from_hook: true,
        })
        .await;
    // Sibling written & initially misclassified as Edit (baseline == 700, +0 compensation)
    fs::write(&sibling, make_lines(700, "crud")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: sibling.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "write".into(),
            from_hook: true,
        })
        .await;
    while rx.try_recv().is_ok() {}

    // apply_git_stats updates BOTH batch_jobs.ts (M) AND crud.ts (?? -> baseline=0):
    // batch_jobs.ts MUST be emitted with gutted_pct == 0 (not stale 97%!).
    let mut stats = HashMap::new();
    stats.insert(
        "batch_jobs.ts".into(),
        GitFileStat {
            status: "M".into(),
            added: 30,
            removed: 1000,
        },
    );
    stats.insert(
        "crud.ts".into(),
        GitFileStat {
            status: "??".into(),
            added: 700,
            removed: 0,
        },
    );
    let canon_repo = fs::canonicalize(&repo).unwrap();
    state
        .apply_git_stats(&canon_repo, Some("main".into()), stats.clone())
        .await;
    let ev = rx.try_recv().expect("expected GitStats event");
    let StreamEvent::GitStats { files, .. } = ev else {
        panic!("expected GitStats");
    };
    let emitted_mono = files
        .iter()
        .find(|f| f.filename == "batch_jobs.ts")
        .unwrap();
    assert_eq!(emitted_mono.signals.gutted_pct, 0);

    // Repeating the identical git_stats must emit ZERO events (no-op suppression)
    state
        .apply_git_stats(&canon_repo, Some("main".into()), stats)
        .await;
    assert!(
        rx.try_recv().is_err(),
        "no-op GitStats should be suppressed"
    );

    // Clean commit must reset non-GUT signals too (e.g. escape_delta)
    {
        let mut inner = state.inner.write().await;
        for f in inner.files.values_mut() {
            f.signals.escape_delta = 2;
            f.signals.oscillating = true;
        }
    }
    state
        .apply_git_stats(&canon_repo, Some("main".into()), HashMap::new())
        .await;
    let snap = state.snapshot().await;
    for f in snap.files {
        assert!(f.signals.is_empty(), "signals must reset on clean commit");
    }
}

#[tokio::test]
async fn read_hook_does_not_suppress_immediate_fs_edit() {
    let dir = make_tempdir("read-edit");
    let repo = dir.0.join("read-edit");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let file = repo.join("app.ts");
    fs::write(&file, make_lines(40, "v1")).unwrap();

    let state = test_state(&dir.0);

    state
        .record_file_pulse(FilePulseInput {
            raw_path: file.to_str().unwrap(),
            action: PulseAction::Read,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "read".into(),
            from_hook: true,
        })
        .await;

    fs::write(&file, make_lines(55, "v2")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: file.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "fs edit".into(),
            from_hook: false,
        })
        .await;

    let snap = state.snapshot().await;
    let node = snap.files.iter().find(|f| f.filename == "app.ts").unwrap();
    assert_eq!(node.last_action, PulseAction::Edit);
    assert_eq!(node.line_count, Some(55));
}

#[tokio::test]
async fn mid_write_zero_line_hook_avoids_fake_gut_and_refresh_recomputes_signals() {
    let dir = make_tempdir("otrunc-refresh");
    let repo = dir.0.join("app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let file = repo.join("BillingPanels.tsx");
    fs::write(&file, make_lines(600, "panel")).unwrap();

    let state = test_state(&dir.0);
    // Initial edit seeds baseline at 600L
    state
        .record_file_pulse(FilePulseInput {
            raw_path: file.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "edit 1".into(),
            from_hook: true,
        })
        .await;

    // Simulate O_TRUNC mid-write: 0 bytes on disk during tool_execution_start hook
    fs::write(&file, "").unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: file.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "edit 2".into(),
            from_hook: true,
        })
        .await;
    let snap_mid = state.snapshot().await;
    let node_mid = snap_mid
        .files
        .iter()
        .find(|f| f.filename == "BillingPanels.tsx")
        .unwrap();
    assert_eq!(node_mid.signals.gutted_pct, 0);
    assert_eq!(node_mid.line_count, Some(600));

    // Genuine write finishes with 620 lines + 1 escape hatch -> refresh_file_metrics picks up both
    let mut updated = make_lines(619, "panel");
    updated.push_str("// @ts-ignore\n");
    fs::write(&file, updated).unwrap();
    state.refresh_file_metrics(file.to_str().unwrap()).await;

    let snap_after = state.snapshot().await;
    let node_after = snap_after
        .files
        .iter()
        .find(|f| f.filename == "BillingPanels.tsx")
        .unwrap();
    assert_eq!(node_after.line_count, Some(620));
    assert_eq!(node_after.signals.gutted_pct, 0);
    assert_eq!(node_after.signals.escape_delta, 1);

    // Genuine truncation to 0 lines IS caught by refresh_file_metrics
    fs::write(&file, "").unwrap();
    state.refresh_file_metrics(file.to_str().unwrap()).await;
    let snap_trunc = state.snapshot().await;
    let node_trunc = snap_trunc
        .files
        .iter()
        .find(|f| f.filename == "BillingPanels.tsx")
        .unwrap();
    assert_eq!(node_trunc.line_count, Some(0));
    assert_eq!(node_trunc.signals.gutted_pct, 100);
}

#[tokio::test]
async fn watcher_before_hook_back_attributes_create_without_double_counting_thrash() {
    let dir = make_tempdir("back-attr");
    let repo = dir.0.join("app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let new_file = repo.join("crud.ts");
    fs::write(&new_file, make_lines(220, "crud")).unwrap();

    let state = test_state(&dir.0);
    // Watcher fires RenameMode::To (Edit) before hook arrives
    state
        .record_file_pulse(FilePulseInput {
            raw_path: new_file.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "fs edit".into(),
            from_hook: false,
        })
        .await;
    // Hook arrives immediately after as Create
    state
        .record_file_pulse(FilePulseInput {
            raw_path: new_file.to_str().unwrap(),
            action: PulseAction::Create,
            agent_id: Some("a1".into()),
            agent_label: Some("agent-1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "write crud.ts".into(),
            from_hook: true,
        })
        .await;

    let snap = state.snapshot().await;
    let node = snap.files.iter().find(|f| f.filename == "crud.ts").unwrap();
    assert_eq!(node.last_action, PulseAction::Create);
    assert_eq!(node.baseline_line_count, Some(0));
    assert_eq!(node.last_agent_id.as_deref(), Some("a1"));
    assert_eq!(node.recent_mutations_3m, 1);
}

#[tokio::test]
async fn clone_peer_reverse_link_clears_and_non_git_repos_coalesce() {
    let dir = make_tempdir("clone-coalesce");
    let proj = dir.0.join("video-proj");
    let scenes = proj.join("src/scenes");
    fs::create_dir_all(&scenes).unwrap();
    fs::write(proj.join("Cargo.toml"), "[package]\nname = \"v\"\n").unwrap();

    let shared = (0..12)
        .map(|i| format!("pub fn shared_step_{i}(val: usize) -> usize {{ val + {i} * 3 }}\n"))
        .collect::<String>();
    let file_a = scenes.join("scene_a.rs");
    let file_b = scenes.join("scene_b.rs");
    fs::write(&file_a, &shared).unwrap();
    fs::write(&file_b, &shared).unwrap();

    let state = test_state(&dir.0);
    for p in [&file_a, &file_b] {
        state
            .record_file_pulse(FilePulseInput {
                raw_path: p.to_str().unwrap(),
                action: PulseAction::Create,
                agent_id: Some("a1".into()),
                agent_label: Some("a1".into()),
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "create".into(),
                from_hook: true,
            })
            .await;
    }

    let snap1 = state.snapshot().await;
    assert_eq!(snap1.repos.len(), 1);
    assert_eq!(snap1.repos[0].name, "video-proj");
    assert!(
        snap1
            .files
            .iter()
            .all(|f| f.clones.len() == 1 && f.repo_root == snap1.repos[0].root)
    );

    // Rewrite scene_a so it no longer clones scene_b -> scene_b's reverse link MUST be purged!
    fs::write(&file_a, make_lines(15, "unique_a")).unwrap();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: file_a.to_str().unwrap(),
            action: PulseAction::Edit,
            agent_id: Some("a1".into()),
            agent_label: Some("a1".into()),
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: "dedup".into(),
            from_hook: true,
        })
        .await;

    let snap2 = state.snapshot().await;
    for f in snap2.files {
        assert!(
            f.clones.is_empty(),
            "stale clone link remained on {}",
            f.filename
        );
    }
}

#[tokio::test]
async fn agent_updates_diff_gate_delta_omit_output_tail_and_prune_subagents() {
    use pulse_protocol::{AgentStatus, StreamEvent, SubagentInfo};

    let dir = make_tempdir("agent-diff-gate");
    let state = test_state(&dir.0);
    let mut rx = state.subscribe_events();

    let t0 = 1_000_000u64;
    state
        .upsert_agent_with(
            "a1",
            || {
                let mut a = crate::state::default_agent_info(
                    "a1".into(),
                    "pi".into(),
                    "agent-1".into(),
                    AgentStatus::Working,
                    t0,
                );
                a.output_tail = Some("42 tests passed".into());
                a
            },
            |_, _| true,
        )
        .await;
    let first = rx.try_recv().expect("first insert emits");
    let StreamEvent::AgentUpdate { agent, .. } = first else {
        panic!("expected AgentUpdate");
    };
    assert_eq!(agent.output_tail.as_deref(), Some("42 tests passed"));

    // Timestamp-only mutation must emit ZERO events
    state
        .mutate_agent_if_present("a1", |a| {
            a.updated_at_ms = t0 + 50;
            true
        })
        .await;
    assert!(
        rx.try_recv().is_err(),
        "timestamp-only update must not emit"
    );

    // Tool change with unchanged output_tail MUST omit output_tail on the wire (None)
    state
        .mutate_agent_if_present("a1", |a| {
            a.active_tool = Some("edit".into());
            a.updated_at_ms = t0 + 100;
            true
        })
        .await;
    let second = rx.try_recv().expect("tool change emits");
    let StreamEvent::AgentUpdate { agent: a2, .. } = second else {
        panic!("expected AgentUpdate");
    };
    assert_eq!(a2.active_tool.as_deref(), Some("edit"));
    assert_eq!(
        a2.output_tail, None,
        "unchanged output_tail omitted on wire"
    );

    // Snapshot STILL retains the full output_tail in daemon memory
    let snap = state.snapshot().await;
    assert_eq!(
        snap.agents[0].output_tail.as_deref(),
        Some("42 tests passed")
    );

    // Explicit clear of output_tail emits Some("") sentinel so UI clears cache
    state
        .mutate_agent_if_present("a1", |a| {
            a.output_tail = None;
            a.updated_at_ms = t0 + 200;
            true
        })
        .await;
    let third = rx.try_recv().expect("clear emits");
    let StreamEvent::AgentUpdate { agent: a3, .. } = third else {
        panic!("expected AgentUpdate");
    };
    assert_eq!(a3.output_tail.as_deref(), Some(""));

    // Subagent timestamp preservation + TTL pruning
    let done_sub = SubagentInfo {
        id: "sub-1".into(),
        role: Some("reviewer".into()),
        status: AgentStatus::Done,
        active_tool: None,
        active_path: None,
        updated_at_ms: t0,
    };
    let merged1 = crate::state::merge_subagents_with_ttl(&[], vec![done_sub.clone()], t0);
    assert_eq!(merged1.len(), 1);
    let mut refreshed = done_sub;
    refreshed.updated_at_ms = t0 + 100_000;
    let merged2 =
        crate::state::merge_subagents_with_ttl(&merged1, vec![refreshed.clone()], t0 + 100_000);
    assert_eq!(merged2.len(), 1);
    assert_eq!(
        merged2[0].updated_at_ms, t0,
        "unchanged subagent keeps prior timestamp"
    );
    refreshed.updated_at_ms = t0 + 200_000;
    let merged3 = crate::state::merge_subagents_with_ttl(&merged2, vec![refreshed], t0 + 200_000);
    assert!(merged3.is_empty(), "expired done subagent should be pruned");
}

#[tokio::test]
async fn tracked_git_deletions_emit_live_file_pulse_without_startup_flood_or_resurrection() {
    use pulse_protocol::StreamEvent;

    let dir = make_tempdir("tracked-del");
    let repo = dir.0.join("app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    let canon_repo = fs::canonicalize(&repo).unwrap();
    let state = test_state(&dir.0);
    let mut rx = state.subscribe_events();

    // First poll with a pre-existing `D` file must NOT seed or flood FilePulse
    let mut init_stats = HashMap::new();
    init_stats.insert(
        "old/Legacy.ts".into(),
        GitFileStat {
            status: "D".into(),
            added: 0,
            removed: 400,
        },
    );
    state
        .apply_git_stats(&canon_repo, Some("main".into()), init_stats.clone())
        .await;
    while let Ok(ev) = rx.try_recv() {
        assert!(
            !matches!(ev, StreamEvent::FilePulse { .. }),
            "startup pre-existing deletion must not emit FilePulse"
        );
    }
    assert!(state.snapshot().await.files.is_empty());

    // Live deletion during session emits FilePulse with removed line count as baseline
    let mut live_stats = init_stats;
    live_stats.insert(
        "src/AnalyticsDrilldown.ts".into(),
        GitFileStat {
            status: "D".into(),
            added: 0,
            removed: 902,
        },
    );
    state
        .apply_git_stats(&canon_repo, Some("main".into()), live_stats.clone())
        .await;
    let mut saw_del_pulse = false;
    while let Ok(ev) = rx.try_recv() {
        if let StreamEvent::FilePulse { file, .. } = ev
            && file.filename == "AnalyticsDrilldown.ts"
        {
            assert!(file.deleted);
            assert_eq!(file.baseline_line_count, Some(902));
            assert_eq!(file.lines_removed, 902);
            saw_del_pulse = true;
        }
    }
    assert!(saw_del_pulse, "live tracked deletion must emit FilePulse");

    // If pruned after TTL while still uncommitted `D`, next git_stats must NOT resurrect it
    state.inner.write().await.files.clear();
    state
        .apply_git_stats(&canon_repo, Some("main".into()), live_stats)
        .await;
    assert!(
        state.snapshot().await.files.is_empty(),
        "pruned D file must not resurrect"
    );
}
