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
