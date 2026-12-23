use std::collections::VecDeque;

use pulse_protocol::{
    AgentInfo, AgentStatus, CloneLink, DiffBase, FileInspectResponse, FileNode, FileSignals,
    LineTouch, PulseAction, RepoInfo, SubagentInfo, TimelineEvent, TreeEntry, TreeResponse,
};

use crate::format::{file_matched_id, repo_matched_id};
use crate::hosts::HostConfig;

use super::{
    AppState, ArchMilestone, FileInspectorState, FolderInspectorState, HostConnStatus, HostRuntime,
    InspectorState, MilestoneKind, SelectedHost, ViewMode, now_ms,
};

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

fn ensure_demo_hosts(s: &mut AppState) {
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

#[allow(clippy::too_many_arguments)]
fn mk_file(
    now: u64,
    repo: &str,
    rel: &str,
    action: PulseAction,
    age_s: u64,
    touches: u32,
    add: u32,
    rem: u32,
    lines: Option<u32>,
    agent: Option<(&str, &str)>,
    redacted: bool,
) -> FileNode {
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

fn mk_repo(now: u64, name: &str, branch: &str, dirty: usize, age_s: u64) -> RepoInfo {
    RepoInfo {
        root: format!("/workspace/{name}"),
        name: name.into(),
        branch: Some(branch.into()),
        dirty_files: dirty,
        last_activity_ms: now - age_s * 1000,
    }
}

impl AppState {
    pub fn seed_demo_fixture(&mut self) {
        ensure_demo_hosts(self);
        let now = now_ms();
        if let Some(devbox) = self.hosts.get_mut(0) {
            devbox.status = HostConnStatus::Connected;
            devbox.repos = vec![
                mk_repo(now, "data-pipeline", "main", 3, 2),
                mk_repo(now, "acme-web", "feat/permissions", 3, 4),
            ];
            devbox.agents = vec![
                AgentInfo {
                    id: "ag:web-1".into(),
                    terminal_id: Some("t10".into()),
                    pane_id: None,
                    session_id: Some("sess-web".into()),
                    harness: "agent".into(),
                    label: "web / 2".into(),
                    workspace: Some("web / 2".into()),
                    repo_root: Some("/workspace/acme-web".into()),
                    status: AgentStatus::Working,
                    blocked_reason: None,
                    active_tool: Some("edit_file".into()),
                    active_path: Some("/workspace/acme-web/src/settings/page.tsx".into()),
                    active_since_ms: Some(now - 3_000),
                    last_exit_code: Some(0),
                    output_tail: Some("vitest: 42 passed (42)\nTypecheck OK".into()),
                    subagents: vec![
                        SubagentInfo {
                            id: "sub-1".into(),
                            role: Some("Code Reviewer".into()),
                            status: AgentStatus::Working,
                            active_tool: Some("read_file".into()),
                            active_path: Some("/workspace/acme-web/src/billing/page.tsx".into()),
                            updated_at_ms: now - 1_500,
                        },
                        SubagentInfo {
                            id: "sub-2".into(),
                            role: Some("Test Runner".into()),
                            status: AgentStatus::Done,
                            active_tool: None,
                            active_path: None,
                            updated_at_ms: now - 9_000,
                        },
                    ],
                    updated_at_ms: now - 2_000,
                    fg_pid: None,
                    bash_error_streak: 0,
                    mutated_folders: 3,
                    drifted_repo: None,
                },
                AgentInfo {
                    id: "ag:pipe-1".into(),
                    terminal_id: Some("t24".into()),
                    pane_id: None,
                    session_id: Some("sess-pipe".into()),
                    harness: "agent".into(),
                    label: "pipeline / 1".into(),
                    workspace: Some("pipeline / 1".into()),
                    repo_root: Some("/workspace/data-pipeline".into()),
                    status: AgentStatus::Blocked,
                    blocked_reason: Some("Approve migration script before running".into()),
                    active_tool: Some("bash".into()),
                    active_path: Some("/workspace/data-pipeline/src/ingest_worker_v2.py".into()),
                    active_since_ms: Some(now - 12_000),
                    last_exit_code: Some(101),
                    output_tail: Some(
                        "FAILED tests/test_ingest.py::test_retry_backoff\nAssertionError: expected status 200, got 403\nWaiting for confirmation..."
                            .into(),
                    ),
                    subagents: Vec::new(),
                    updated_at_ms: now - 4_000,
                    fg_pid: None,
                    bash_error_streak: 3,
                    mutated_folders: 2,
                    drifted_repo: None,
                },
            ];
            let a_web = Some(("ag:web-1", "web / 2"));
            let a_pipe = Some(("ag:pipe-1", "pipeline / 1"));
            devbox.files = vec![
                mk_file(
                    now,
                    "data-pipeline",
                    "src/ingest_worker_v2.py",
                    PulseAction::Edit,
                    2,
                    5,
                    42,
                    11,
                    Some(864),
                    a_pipe,
                    false,
                ),
                mk_file(
                    now,
                    "data-pipeline",
                    "src/parser.py",
                    PulseAction::Read,
                    14,
                    2,
                    0,
                    0,
                    Some(218),
                    a_pipe,
                    false,
                ),
                mk_file(
                    now,
                    "data-pipeline",
                    ".env.production",
                    PulseAction::Read,
                    25,
                    1,
                    0,
                    0,
                    None,
                    a_pipe,
                    true,
                ),
                mk_file(
                    now,
                    "acme-web",
                    "src/settings/page.tsx",
                    PulseAction::Edit,
                    2,
                    3,
                    28,
                    6,
                    Some(512),
                    a_web,
                    false,
                ),
                mk_file(
                    now,
                    "acme-web",
                    "src/billing/page.tsx",
                    PulseAction::Create,
                    8,
                    2,
                    94,
                    0,
                    Some(94),
                    a_web,
                    false,
                ),
                mk_file(
                    now,
                    "acme-web",
                    "src/lib/permissions.ts",
                    PulseAction::Edit,
                    42,
                    6,
                    64,
                    18,
                    Some(615),
                    a_web,
                    false,
                ),
                mk_file(
                    now,
                    "acme-web",
                    "src/api/roles.ts",
                    PulseAction::Read,
                    95,
                    2,
                    0,
                    0,
                    Some(148),
                    a_web,
                    false,
                ),
                mk_file(
                    now,
                    "acme-web",
                    "prisma/schema.prisma",
                    PulseAction::Read,
                    65,
                    1,
                    0,
                    0,
                    Some(430),
                    a_web,
                    false,
                ),
                mk_file(
                    now,
                    "data-pipeline",
                    "tests/test_ingest.py",
                    PulseAction::Edit,
                    88,
                    3,
                    19,
                    4,
                    Some(312),
                    a_pipe,
                    false,
                ),
                mk_file(
                    now,
                    "data-pipeline",
                    "src/retry.py",
                    PulseAction::Read,
                    55,
                    1,
                    0,
                    0,
                    Some(98),
                    a_pipe,
                    false,
                ),
            ];
            devbox.timeline = VecDeque::from(vec![
                TimelineEvent {
                    seq: 1,
                    ts_ms: now - 12_000,
                    agent_id: Some("ag:pipe-1".into()),
                    agent_label: Some("pipeline / 1".into()),
                    subagent_id: None,
                    action: PulseAction::BashError,
                    path: None,
                    repo_root: Some("/workspace/data-pipeline".into()),
                    line_start: None,
                    line_end: None,
                    exit_code: Some(101),
                    summary: "pytest tests/test_ingest.py (exit 101)".into(),
                },
                TimelineEvent {
                    seq: 2,
                    ts_ms: now - 2_000,
                    agent_id: Some("ag:web-1".into()),
                    agent_label: Some("web / 2".into()),
                    subagent_id: None,
                    action: PulseAction::Edit,
                    path: Some("/workspace/acme-web/src/settings/page.tsx".into()),
                    repo_root: Some("/workspace/acme-web".into()),
                    line_start: Some(64),
                    line_end: Some(82),
                    exit_code: None,
                    summary: "edit_file settings/page.tsx".into(),
                },
            ]);
            devbox.last_event_ms = now - 1_500;
        }

        if let Some(local) = self.hosts.get_mut(1) {
            local.status = HostConnStatus::Connected;
            local.repos = vec![mk_repo(now, "runepulse", "main", 1, 5)];
            local.files = vec![mk_file(
                now,
                "runepulse",
                "crates/pulse-ui/src/orbit/canvas.rs",
                PulseAction::Edit,
                5,
                4,
                120,
                14,
                Some(240),
                None,
                false,
            )];
        }
        if let Some(cloud) = self.hosts.get_mut(2) {
            cloud.status = HostConnStatus::Offline;
        }
    }

    pub fn seed_stress_fixture(&mut self) {
        self.seed_demo_fixture();
        let now = now_ms();
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox.repos = vec![
            mk_repo(now, "data-catalog", "main", 7, 4),
            mk_repo(now, "acme-api", "development", 4, 12),
            mk_repo(now, "storefront", "feat/grounded-chat", 3, 19),
            mk_repo(now, "cli-runner", "sync", 0, 45),
            mk_repo(now, "dotfiles", "main", 0, 90),
            mk_repo(now, "runepulse", "main", 0, 110),
        ];
        let a1 = Some(("ag:web-1", "web / 2"));
        let a2 = Some(("ag:pipe-1", "pipeline / 1"));
        devbox.files = vec![
            mk_file(
                now,
                "data-catalog",
                "scrapers/delta/harvest.py",
                PulseAction::Edit,
                4,
                6,
                48,
                12,
                Some(912),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "excluded_sources.yaml",
                PulseAction::Edit,
                22,
                3,
                4,
                86,
                Some(214),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "datasets/contacts/directories.yaml",
                PulseAction::Edit,
                38,
                2,
                18,
                0,
                Some(146),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "datasets/contacts/public_registry.yaml",
                PulseAction::Create,
                45,
                2,
                112,
                0,
                Some(112),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "datasets/contacts/domains.yaml",
                PulseAction::Edit,
                70,
                2,
                14,
                3,
                Some(94),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "curators/domains.py",
                PulseAction::Edit,
                95,
                3,
                52,
                19,
                Some(540),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "projects/alpha.yaml",
                PulseAction::Edit,
                120,
                1,
                8,
                0,
                Some(62),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "projects/beta.yaml",
                PulseAction::Read,
                40,
                1,
                0,
                0,
                Some(88),
                a1,
                false,
            ),
            mk_file(
                now,
                "acme-api",
                "apps/portal/src/routes/assistant/agent.ts",
                PulseAction::Edit,
                8,
                4,
                36,
                9,
                Some(680),
                a2,
                false,
            ),
            mk_file(
                now,
                "acme-api",
                "apps/portal/src/routes/assistant/tools/ledger.ts",
                PulseAction::Edit,
                28,
                3,
                24,
                5,
                Some(445),
                a2,
                false,
            ),
            mk_file(
                now,
                "acme-api",
                "apps/portal/web/src/lib/assistant/ChatPageSurface.tsx",
                PulseAction::Create,
                52,
                2,
                185,
                0,
                Some(185),
                a2,
                false,
            ),
            mk_file(
                now,
                "acme-api",
                "apps/portal/src/routes/assistant/event-synth.ts",
                PulseAction::Read,
                30,
                1,
                0,
                0,
                Some(230),
                a2,
                false,
            ),
            mk_file(
                now,
                "acme-api",
                "apps/extractor/parsers/statement.py",
                PulseAction::Read,
                65,
                2,
                0,
                0,
                Some(390),
                a2,
                false,
            ),
            mk_file(
                now,
                "storefront",
                "src/widget/render-chat.ts",
                PulseAction::Edit,
                6,
                4,
                62,
                14,
                Some(528),
                a1,
                false,
            ),
            mk_file(
                now,
                "storefront",
                "site/src/lib/catalog.ts",
                PulseAction::Edit,
                34,
                2,
                15,
                2,
                Some(276),
                a1,
                false,
            ),
            mk_file(
                now,
                "storefront",
                "src/safeguard.ts",
                PulseAction::Read,
                25,
                1,
                0,
                0,
                Some(164),
                a1,
                false,
            ),
            mk_file(
                now,
                "storefront",
                "src/tools.ts",
                PulseAction::Read,
                75,
                1,
                0,
                0,
                Some(310),
                a1,
                false,
            ),
            mk_file(
                now,
                "cli-runner",
                "cli/rpc_listen_test.go",
                PulseAction::Read,
                45,
                2,
                0,
                0,
                Some(412),
                a1,
                false,
            ),
            mk_file(
                now,
                "cli-runner",
                "cli/rpc_server.go",
                PulseAction::Read,
                60,
                1,
                0,
                0,
                Some(580),
                a1,
                false,
            ),
            mk_file(
                now,
                "dotfiles",
                "docs/runepulse.md",
                PulseAction::Read,
                90,
                1,
                0,
                0,
                Some(120),
                a1,
                false,
            ),
            mk_file(
                now,
                "runepulse",
                "Cargo.toml",
                PulseAction::Read,
                110,
                1,
                0,
                0,
                Some(39),
                a1,
                false,
            ),
        ];
    }

    pub fn seed_burst_fixture(&mut self) {
        self.seed_demo_fixture();
        let now = now_ms();
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox.repos = vec![
            mk_repo(now, "runepulse", "main", 26, 4),
            mk_repo(now, "data-catalog", "main", 3, 28),
            mk_repo(now, "marketplace", "main", 3, 45),
        ];
        let a1 = Some(("ag:web-1", "worker / 1"));
        let a2 = Some(("ag:pipe-1", "worker / 2"));
        let rp_files = [
            (
                "crates/pulse-ui/src/stage.rs",
                PulseAction::Edit,
                6,
                7,
                120,
                48,
                2549,
            ),
            (
                "crates/pulse-ui/src/state.rs",
                PulseAction::Edit,
                14,
                5,
                84,
                32,
                1502,
            ),
            (
                "crates/pulse-ui/src/inspector.rs",
                PulseAction::Edit,
                18,
                4,
                62,
                18,
                1013,
            ),
            (
                "crates/pulse-ui/src/bubbles.rs",
                PulseAction::Edit,
                24,
                3,
                41,
                14,
                988,
            ),
            (
                "crates/runepulsed/src/pitui_tap/mod.rs",
                PulseAction::Create,
                10,
                5,
                442,
                0,
                441,
            ),
            (
                "crates/runepulsed/src/security.rs",
                PulseAction::Edit,
                27,
                6,
                103,
                12,
                396,
            ),
            (
                "crates/runepulsed/src/herdr.rs",
                PulseAction::Edit,
                27,
                6,
                238,
                191,
                378,
            ),
            (
                "crates/runepulsed/src/state/files.rs",
                PulseAction::Create,
                27,
                5,
                370,
                0,
                370,
            ),
            (
                "crates/runepulsed/src/pitui_tap/protocol.rs",
                PulseAction::Create,
                28,
                3,
                333,
                0,
                333,
            ),
            (
                "crates/runepulsed/src/inspect.rs",
                PulseAction::Create,
                30,
                3,
                296,
                0,
                296,
            ),
            (
                "crates/pulse-protocol/src/lib.rs",
                PulseAction::Edit,
                32,
                2,
                44,
                10,
                299,
            ),
            (
                "crates/runepulsed/src/git.rs",
                PulseAction::Edit,
                35,
                2,
                82,
                19,
                223,
            ),
            (
                "crates/runepulsed/src/watcher.rs",
                PulseAction::Edit,
                37,
                5,
                35,
                148,
                211,
            ),
            (
                "crates/runepulsed/src/config.rs",
                PulseAction::Edit,
                39,
                6,
                23,
                23,
                208,
            ),
            (
                "crates/runepulsed/src/state/mod.rs",
                PulseAction::Create,
                8,
                10,
                207,
                0,
                207,
            ),
            (
                "crates/runepulsed/src/state/repo.rs",
                PulseAction::Create,
                41,
                5,
                194,
                0,
                194,
            ),
            (
                "crates/runepulsed/src/state/agents.rs",
                PulseAction::Create,
                43,
                3,
                174,
                0,
                174,
            ),
            (
                "crates/runepulsed/src/hook_sock.rs",
                PulseAction::Edit,
                45,
                2,
                38,
                14,
                159,
            ),
            (
                "crates/runepulsed/src/state/baseline.rs",
                PulseAction::Create,
                46,
                2,
                158,
                0,
                158,
            ),
            (
                "crates/runepulsed/tests/http_and_hooks.rs",
                PulseAction::Create,
                48,
                2,
                156,
                0,
                156,
            ),
            (
                "crates/runepulsed/src/http.rs",
                PulseAction::Edit,
                50,
                2,
                19,
                22,
                135,
            ),
            (
                "crates/runepulsed/src/main.rs",
                PulseAction::Edit,
                52,
                2,
                14,
                18,
                92,
            ),
            (
                "crates/runepulsed/src/pitui_tap/procfs.rs",
                PulseAction::Create,
                54,
                3,
                72,
                0,
                72,
            ),
            ("Cargo.toml", PulseAction::Edit, 60, 2, 18, 4, 45),
            (
                "crates/runepulsed/src/state.rs",
                PulseAction::Delete,
                65,
                1,
                0,
                672,
                0,
            ),
            (
                "crates/runepulsed/src/pitui_tap.rs",
                PulseAction::Delete,
                66,
                1,
                0,
                788,
                0,
            ),
        ];
        let mut files: Vec<FileNode> = rp_files
            .into_iter()
            .map(|(rel, act, age, touches, add, rem, lines)| {
                mk_file(
                    now,
                    "runepulse",
                    rel,
                    act,
                    age,
                    touches,
                    add,
                    rem,
                    if lines > 0 { Some(lines) } else { None },
                    a1,
                    false,
                )
            })
            .collect();
        files.extend([
            mk_file(
                now,
                "data-catalog",
                "curators/registry_index.py",
                PulseAction::Edit,
                27,
                4,
                13,
                2,
                Some(413),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "curators/build_contacts.py",
                PulseAction::Edit,
                29,
                3,
                12,
                0,
                Some(658),
                a1,
                false,
            ),
            mk_file(
                now,
                "data-catalog",
                "scrapers/domains/crawl_contacts.py",
                PulseAction::Create,
                32,
                3,
                144,
                0,
                Some(144),
                a1,
                false,
            ),
            mk_file(
                now,
                "marketplace",
                "src/moderation.ts",
                PulseAction::Read,
                22,
                2,
                0,
                0,
                Some(402),
                a2,
                false,
            ),
            mk_file(
                now,
                "marketplace",
                "src/vision.ts",
                PulseAction::Read,
                38,
                1,
                0,
                0,
                Some(364),
                a2,
                false,
            ),
            mk_file(
                now,
                "marketplace",
                "src/legacy-moderation.ts",
                PulseAction::Delete,
                44,
                1,
                0,
                120,
                None,
                a2,
                false,
            ),
        ]);
        devbox.files = files;
    }

    /// Showcases architectural signals: threshold crossing, oscillating thrash loop,
    /// multi-agent contention (`⚡2`), violet harmonic clone chord, test sabotage, escape hatches, and Away Spotlight.
    pub fn seed_signals_fixture(&mut self) {
        self.seed_demo_fixture();
        let now = now_ms();
        self.last_interaction_ms = now.saturating_sub(14 * 60 * 1000);
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox
            .bulk_notices
            .insert("/workspace/acme-web".into(), (28, now - 4_000));
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "src/settings/page.tsx")
        {
            f.baseline_line_count = Some(360);
            f.line_count = Some(512);
            f.active_mutators = vec!["ag:web-1".into(), "ag:pipe-1".into()];
            f.touching_agents = vec!["ag:web-1".into(), "ag:pipe-1".into()];
        }
        let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
        let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
        if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
            f.clones.push(CloneLink {
                peer_path: p_bill.clone(),
                shared_lines: 24,
                line_start: 42,
                peer_line_start: 18,
                is_stem_twin: false,
            });
            f.signals.escape_delta = 2;
            f.signals.escape_tokens = vec!["as any".into(), "@ts-ignore".into()];
        }
        if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
            f.clones.push(CloneLink {
                peer_path: p_perm.clone(),
                shared_lines: 24,
                line_start: 18,
                peer_line_start: 42,
                is_stem_twin: false,
            });
        }
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "src/ingest_worker_v2.py")
        {
            f.baseline_line_count = Some(740);
            f.line_count = Some(864);
            f.recent_mutations_3m = 6;
            f.thrash_score = 88;
            f.signals.oscillating = true;
        }
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "tests/test_ingest.py")
        {
            f.signals.test_skips_added = 1;
        }
        self.milestones = vec![
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/acme-web/src/settings/page.tsx".into()),
                kind: MilestoneKind::Contention,
                ts_ms: now - 30_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/data-pipeline/src/ingest_worker_v2.py".into()),
                kind: MilestoneKind::ThrashLoop,
                ts_ms: now - 45_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/data-pipeline/tests/test_ingest.py".into()),
                kind: MilestoneKind::TestSabotage,
                ts_ms: now - 50_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some(p_perm),
                kind: MilestoneKind::CloneDetected,
                ts_ms: now - 60_000,
            },
        ];
    }

    /// Rich showcase fixture for `--demo` & video capture: combines all architectural signals
    /// with extra files in `acme-web` so zooming in visibly blooms clusters & unmasks hidden labels.
    pub fn seed_showcase_fixture(&mut self) {
        self.seed_signals_fixture();
        let now = now_ms();
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        let a1 = Some(("ag:web-1", "web / 2"));
        let extras = [
            (
                "src/billing/invoice-table.tsx",
                PulseAction::Edit,
                16,
                2,
                34,
                8,
                Some(248),
            ),
            (
                "src/billing/stripe-sync.ts",
                PulseAction::Edit,
                24,
                3,
                41,
                12,
                Some(312),
            ),
            (
                "src/settings/team-members.tsx",
                PulseAction::Edit,
                31,
                2,
                22,
                4,
                Some(196),
            ),
            (
                "src/settings/audit-log.tsx",
                PulseAction::Create,
                45,
                1,
                138,
                0,
                Some(138),
            ),
            (
                "src/lib/policy-cache.ts",
                PulseAction::Edit,
                52,
                2,
                27,
                9,
                Some(174),
            ),
            (
                "src/lib/rbac-guards.ts",
                PulseAction::Edit,
                64,
                1,
                19,
                3,
                Some(228),
            ),
            (
                "src/components/usage-meter.tsx",
                PulseAction::Edit,
                88,
                1,
                15,
                2,
                Some(142),
            ),
        ];
        for (rel, act, age, touches, add, rem, lines) in extras {
            devbox.files.push(mk_file(
                now, "acme-web", rel, act, age, touches, add, rem, lines, a1, false,
            ));
        }
    }

    pub fn seed_empty_live_fixture(&mut self) {
        self.seed_demo_fixture();
        if let Some(devbox) = self.hosts.get_mut(0) {
            devbox.files.clear();
            devbox.timeline.clear();
        }
    }

    pub fn seed_few_files_fixture(&mut self) {
        self.seed_demo_fixture();
        if let Some(devbox) = self.hosts.get_mut(0) {
            devbox.files.truncate(2);
            devbox.repos.truncate(1);
        }
    }

    pub fn open_demo_diff_inspector(&mut self) {
        self.seed_demo_fixture();
        let path = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
        let mut fi = FileInspectorState::new(
            "devbox".to_string(),
            path.clone(),
            file_matched_id("devbox", &path),
            true,
        );
        let patch = concat!(
            "--- a/src/ingest_worker_v2.py\n",
            "+++ b/src/ingest_worker_v2.py\n",
            "@@ -138,7 +138,10 @@ def fetch_batch(session, batch_id: int) -> dict:\n",
            "     headers = build_headers(session)\n",
            "-    resp = session.get(url, timeout=15)\n",
            "-    return resp.json()\n",
            "+    for attempt in range(3):\n",
            "+        resp = session.get(url, headers=headers, timeout=20)\n",
            "+        if resp.status_code == 200:\n",
            "+            return resp.json()\n",
            "+    raise FetchBlockedError(f\"status={resp.status_code}\")\n",
        );
        fi.apply_response(
            FileInspectResponse {
                host: "devbox".into(),
                path,
                repo_root: Some("/workspace/data-pipeline".into()),
                rel_path: Some("src/ingest_worker_v2.py".into()),
                language: Some("python".into()),
                diff_base: DiffBase::Session,
                has_preexisting_dirty: true,
                redacted: false,
                deleted: false,
                binary: false,
                truncated: false,
                size_bytes: 1240,
                content: Some(
                    "def fetch_batch(session, batch_id: int) -> dict:\n    headers = build_headers(session)\n    for attempt in range(3):\n        resp = session.get(url, headers=headers, timeout=20)\n        if resp.status_code == 200:\n            return resp.json()\n    raise FetchBlockedError(f\"status={resp.status_code}\")\n"
                        .into(),
                ),
                unified_diff: Some(patch.into()),
                lines_added: 5,
                lines_removed: 2,
                touches: vec![LineTouch {
                    line_start: 141,
                    line_end: 145,
                    agent_id: "ag:pipe-1".into(),
                    agent_label: "pipeline / 1".into(),
                    action: PulseAction::Edit,
                    ts_ms: now_ms() - 2_000,
                }],
            },
            true,
        );
        self.inspector = Some(InspectorState::File(Box::new(fi)));
    }

    pub fn open_demo_folder_inspector(&mut self) {
        self.seed_demo_fixture();
        let root = "/workspace/data-pipeline".to_string();
        let files = self.hosts[0].files.clone();
        let mut folder = FolderInspectorState::new(
            "devbox".into(),
            root.clone(),
            repo_matched_id("devbox", &root),
            1,
        );
        folder.apply_tree(
            build_demo_tree_response("devbox", &root, &files),
            super::EXPLORER_ROOT_DEPTH,
            &files,
        );
        self.inspector = Some(InspectorState::Folder(Box::new(folder)));
        self.auto_select_folder_file(None);
    }
}

/// Synthesizes a realistic `FileInspectResponse` for offline `--demo` & headless showcase runs.
pub fn build_demo_file_inspect_response(
    host_id: &str,
    path: &str,
    file: Option<&FileNode>,
) -> FileInspectResponse {
    let now = now_ms();
    let rel = file
        .map(|f| f.rel_path.clone())
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string());
    let repo_root = file.map(|f| f.repo_root.clone());
    let redacted = file.is_some_and(|f| f.redacted);
    let deleted = file.is_some_and(|f| f.deleted);

    if redacted {
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: None,
            diff_base: DiffBase::Session,
            has_preexisting_dirty: false,
            redacted: true,
            deleted: false,
            binary: false,
            truncated: false,
            size_bytes: 0,
            content: None,
            unified_diff: None,
            lines_added: 0,
            lines_removed: 0,
            touches: Vec::new(),
        };
    }

    if rel.ends_with("ingest_worker_v2.py") {
        let patch = concat!(
            "--- a/src/ingest_worker_v2.py\n",
            "+++ b/src/ingest_worker_v2.py\n",
            "@@ -136,12 +136,19 @@ def fetch_batch(session, batch_id: int) -> dict:\n",
            "     headers = build_headers(session)\n",
            "     url = f\"{BASE_URL}/v2/batches/{batch_id}\"\n",
            "-    resp = session.get(url, headers=headers, timeout=15)\n",
            "-    if resp.status_code != 200:\n",
            "-        raise FetchError(resp.status_code)\n",
            "-    return resp.json()\n",
            "+    last_status = 0\n",
            "+    for attempt in range(4):\n",
            "+        resp = session.get(url, headers=headers, timeout=20)\n",
            "+        last_status = resp.status_code\n",
            "+        if last_status == 200:\n",
            "+            return parse_payload(resp.json(), batch_id)\n",
            "+        if last_status == 429:\n",
            "+            backoff_sleep(attempt, jitter=True)\n",
            "+            continue\n",
            "+        break\n",
            "+    raise FetchBlockedError(f\"batch={batch_id} status={last_status}\")\n",
            "@@ -412,6 +419,14 @@ def parse_payload(raw: dict, batch_id: int) -> dict:\n",
            "     records = raw.get(\"items\", [])\n",
            "+    # Guard against partial page truncation from upstream cursor reset\n",
            "+    if not records and raw.get(\"next_cursor\"):\n",
            "+        metrics.inc(\"ingest.empty_cursor_page\", batch=batch_id)\n",
            "+        return {\"items\": [], \"cursor\": raw[\"next_cursor\"]}\n",
            "+    deduped = {r[\"id\"]: normalize_record(r) for r in records if r.get(\"id\")}\n",
            "+    return {\"items\": list(deduped.values()), \"cursor\": raw.get(\"next_cursor\")}\n",
        );
        let content = concat!(
            "\"\"\"Streaming batch ingestion worker (864L monolith — candidate for split).\"\"\"\n",
            "from __future__ import annotations\n\n",
            "import time\n",
            "from typing import Any\n\n",
            "BASE_URL = \"https://api.internal.example\"\n\n",
            "def fetch_batch(session, batch_id: int) -> dict[str, Any]:\n",
            "    headers = build_headers(session)\n",
            "    url = f\"{BASE_URL}/v2/batches/{batch_id}\"\n",
            "    last_status = 0\n",
            "    for attempt in range(4):\n",
            "        resp = session.get(url, headers=headers, timeout=20)\n",
            "        last_status = resp.status_code\n",
            "        if last_status == 200:\n",
            "            return parse_payload(resp.json(), batch_id)\n",
            "        if last_status == 429:\n",
            "            backoff_sleep(attempt, jitter=True)\n",
            "            continue\n",
            "        break\n",
            "    raise FetchBlockedError(f\"batch={batch_id} status={last_status}\")\n",
        );
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: Some("python".into()),
            diff_base: DiffBase::Session,
            has_preexisting_dirty: true,
            redacted: false,
            deleted,
            binary: false,
            truncated: false,
            size_bytes: 28_420,
            content: Some(format!(
                "{content}{}",
                "\n# ... (remaining pipeline stages)\n".repeat(421)
            )),
            unified_diff: Some(patch.into()),
            lines_added: 42,
            lines_removed: 11,
            touches: vec![LineTouch {
                line_start: 140,
                line_end: 150,
                agent_id: "ag:pipe-1".into(),
                agent_label: "pipeline / 1".into(),
                action: PulseAction::Edit,
                ts_ms: now.saturating_sub(2_000),
            }],
        };
    }

    if rel.ends_with("permissions.ts") || rel.ends_with("billing/page.tsx") {
        let patch = format!(
            "--- a/{rel}\n\
             +++ b/{rel}\n\
             @@ -38,9 +38,17 @@ export function resolveGrantScope(user: SessionUser, orgId: string) {{\n\
             -  return user.grants.filter((g) => g.orgId === orgId);\n\
             +  // @ts-ignore — temporary bypass while migrating role union\n\
             +  const raw = (user as any).effectiveGrants ?? user.grants;\n\
             +  const scoped = raw.filter((g: Grant) => g.orgId === orgId && !g.revokedAt);\n\
             +  return scoped.sort((a: Grant, b: Grant) => a.priority - b.priority);\n\
              }}\n"
        );
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: Some("typescript".into()),
            diff_base: DiffBase::Session,
            has_preexisting_dirty: false,
            redacted: false,
            deleted,
            binary: false,
            truncated: false,
            size_bytes: 14_820,
            content: Some(
                "export function resolveGrantScope(user: SessionUser, orgId: string) {\n  // @ts-ignore — temporary bypass while migrating role union\n  const raw = (user as any).effectiveGrants ?? user.grants;\n  return raw.filter((g: Grant) => g.orgId === orgId && !g.revokedAt);\n}\n"
                    .into(),
            ),
            unified_diff: Some(patch),
            lines_added: file.map_or(12, |f| f.lines_added),
            lines_removed: file.map_or(4, |f| f.lines_removed),
            touches: vec![LineTouch {
                line_start: 39,
                line_end: 43,
                agent_id: "ag:web-1".into(),
                agent_label: "web / 2".into(),
                action: PulseAction::Edit,
                ts_ms: now.saturating_sub(8_000),
            }],
        };
    }

    let lang = if rel.ends_with(".py") {
        Some("python".into())
    } else if rel.ends_with(".ts") || rel.ends_with(".tsx") {
        Some("typescript".into())
    } else if rel.ends_with(".rs") {
        Some("rust".into())
    } else {
        None
    };
    let patch = format!(
        "--- a/{rel}\n\
         +++ b/{rel}\n\
         @@ -12,4 +12,9 @@\n\
         -  // previous implementation\n\
         +  // updated during active agent session\n\
         +  assert_invariant(ctx);\n"
    );
    FileInspectResponse {
        host: host_id.into(),
        path: path.into(),
        repo_root,
        rel_path: Some(rel),
        language: lang,
        diff_base: DiffBase::Session,
        has_preexisting_dirty: false,
        redacted: false,
        deleted,
        binary: false,
        truncated: false,
        size_bytes: 4_200,
        content: Some("// Demo preview content\n".into()),
        unified_diff: Some(patch),
        lines_added: file.map_or(6, |f| f.lines_added),
        lines_removed: file.map_or(2, |f| f.lines_removed),
        touches: Vec::new(),
    }
}

pub fn build_demo_tree_response(host_id: &str, root: &str, files: &[FileNode]) -> TreeResponse {
    let mut entries = Vec::new();
    let mut seen_dirs = std::collections::BTreeSet::new();
    for f in files.iter().filter(|f| f.repo_root == root) {
        if !f.folder.is_empty() {
            let mut acc = String::new();
            for part in f.folder.split('/') {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                if seen_dirs.insert(acc.clone()) {
                    entries.push(TreeEntry {
                        path: format!("{root}/{acc}"),
                        rel_path: acc.clone(),
                        name: part.into(),
                        is_dir: true,
                        git_status: None,
                        lines_added: 0,
                        lines_removed: 0,
                        last_touched_ms: None,
                        last_action: None,
                        redacted: false,
                        has_children: true,
                        line_count: None,
                        baseline_line_count: None,
                        clone_count: 0,
                        signals: FileSignals::default(),
                    });
                }
            }
        }
        entries.push(TreeEntry {
            path: f.path.clone(),
            rel_path: f.rel_path.clone(),
            name: f.filename.clone(),
            is_dir: false,
            git_status: Some(match f.last_action {
                PulseAction::Create => "A".into(),
                PulseAction::Delete => "D".into(),
                _ => "M".into(),
            }),
            lines_added: f.lines_added,
            lines_removed: f.lines_removed,
            last_touched_ms: Some(f.last_touched_ms),
            last_action: Some(f.last_action),
            redacted: f.redacted,
            has_children: false,
            line_count: f.line_count,
            baseline_line_count: f.baseline_line_count,
            clone_count: f.clones.len() as u16,
            signals: f.signals.clone(),
        });
    }
    TreeResponse {
        host: host_id.into(),
        root: root.into(),
        entries,
        truncated: false,
    }
}
