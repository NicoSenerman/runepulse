mod burst;
mod demo;
mod inspect;
mod signals;
mod stress;

use pulse_protocol::{FileNode, FileSignals, PulseAction, RepoInfo};

use crate::hosts::HostConfig;

use super::{AppState, HostRuntime, SelectedHost, ViewMode};

pub use inspect::{build_demo_file_inspect_response, build_demo_tree_response};

pub type SceneEntry = (&'static str, fn(&mut AppState));

pub const SNAPSHOT_SCENES: &[SceneEntry] = &[
    ("dark", |s| {
        s.seed_demo_fixture();
        s.theme.dark = true;
    }),
    ("light", |s| {
        s.seed_demo_fixture();
        s.theme.dark = false;
    }),
    ("agents", |s| {
        s.seed_demo_fixture();
        s.view_mode = ViewMode::Agents;
    }),
    ("all-hosts", |s| {
        s.seed_demo_fixture();
        s.selected_host = SelectedHost::All;
    }),
    ("few", |s| {
        s.seed_few_files_fixture();
    }),
    ("stress", |s| {
        s.seed_stress_fixture();
    }),
    ("burst", |s| {
        s.seed_burst_fixture();
    }),
    ("signals", |s| {
        s.seed_signals_fixture();
    }),
    ("showcase", |s| {
        s.seed_showcase_fixture();
    }),
    ("story", |s| {
        s.seed_story_start();
    }),
    ("signals-zoom", |s| {
        s.seed_signals_fixture();
        s.theme.variant = crate::theme::MonokaiVariant::Machine;
        let mut tx = rune::Tx::default();
        s.active_camera_mut().set_viewport([1440.0, 820.0]);
        s.active_camera_mut()
            .zoom_at(1.85, [540.0, 410.0], true, &mut tx);
    }),
    ("empty", |s| {
        s.seed_empty_live_fixture();
    }),
    ("inspector-diff", |s| {
        s.open_demo_diff_inspector();
    }),
    ("inspector-folder", |s| {
        s.open_demo_folder_inspector();
    }),
    ("guide", |s| {
        s.seed_demo_fixture();
        s.help_open = true;
    }),
];

pub(super) fn ensure_demo_hosts(s: &mut AppState) {
    let mk_host = |id: &str, url: &str, ssh: Option<&str>| {
        HostRuntime::new(HostConfig {
            id: id.into(),
            label: id.into(),
            url: url.into(),
            zed_ssh: ssh.map(str::to_string),
            bearer_token: None,
            bearer_token_env: None,
        })
    };
    s.hosts = vec![
        mk_host("devbox", "http://devbox:7742", Some("devbox")),
        mk_host("local", "http://127.0.0.1:7742", None),
        mk_host("cloud", "http://cloud-box:7742", Some("cloud-box")),
    ];
    s.selected_host = SelectedHost::One(0);
}

pub(super) struct DemoFileSpec<'a> {
    pub repo: &'a str,
    pub rel: &'a str,
    pub action: PulseAction,
    pub age_s: u64,
    pub touches: u32,
    pub add: u32,
    pub rem: u32,
    pub lines: Option<u32>,
    pub agent: Option<(&'a str, &'a str)>,
    pub redacted: bool,
}

pub(super) fn mk_file(now: u64, spec: DemoFileSpec<'_>) -> FileNode {
    let DemoFileSpec {
        repo,
        rel,
        action,
        age_s,
        touches,
        add,
        rem,
        lines,
        agent,
        redacted,
    } = spec;
    let root = format!("/workspace/{repo}");
    let folder = rel
        .rsplit_once('/')
        .map(|(f, _)| f.to_string())
        .unwrap_or_default();
    let filename = rel
        .rsplit_once('/')
        .map(|(_, n)| n.to_string())
        .unwrap_or_else(|| rel.to_string());
    let ts = now - age_s * 1000;
    let (agent_id, agent_label, touching_agents) = match agent {
        Some((id, lbl)) => (
            Some(id.to_string()),
            Some(lbl.to_string()),
            vec![id.to_string()],
        ),
        None => (None, Some("local".to_string()), Vec::new()),
    };
    FileNode {
        path: format!("{root}/{rel}"),
        repo_root: root,
        rel_path: rel.to_string(),
        folder,
        filename,
        last_action: action,
        last_agent_id: agent_id.clone(),
        last_agent_label: agent_label,
        touching_agents,
        git_status: if action.is_mutation() {
            Some(
                if action == PulseAction::Create {
                    "??"
                } else {
                    "M"
                }
                .into(),
            )
        } else {
            None
        },
        lines_added: add,
        lines_removed: rem,
        redacted,
        deleted: action == PulseAction::Delete,
        first_seen_ms: ts.saturating_sub(60_000),
        last_touched_ms: ts,
        last_mutated_ms: if action.is_mutation() { Some(ts) } else { None },
        touch_count: touches,
        last_line: Some(40),
        line_count: lines,
        baseline_line_count: lines.map(|l| l.saturating_sub(add)),
        recent_mutations_3m: if action.is_mutation() {
            touches.min(8) as u16
        } else {
            0
        },
        thrash_score: if action.is_mutation() && touches >= 5 {
            68
        } else {
            0
        },
        active_mutators: if action.is_mutation() {
            agent_id.into_iter().collect()
        } else {
            Vec::new()
        },
        clones: Vec::new(),
        signals: FileSignals::default(),
    }
}

pub(super) fn mk_repo(now: u64, name: &str, branch: &str, dirty: usize, age_s: u64) -> RepoInfo {
    RepoInfo {
        root: format!("/workspace/{name}"),
        name: name.into(),
        branch: Some(branch.into()),
        dirty_files: dirty,
        last_activity_ms: now - age_s * 1000,
    }
}
