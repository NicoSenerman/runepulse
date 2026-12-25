use std::collections::VecDeque;

use pulse_protocol::{AgentInfo, AgentStatus, PulseAction, SubagentInfo, TimelineEvent};

use super::super::{AppState, HostConnStatus, now_ms};
use super::{DemoFileSpec, ensure_demo_hosts, mk_file, mk_repo};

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
            let specs = [
                (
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
                (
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
                (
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
                (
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
                (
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
                (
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
                (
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
                (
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
                (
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
                (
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
            devbox.files = specs
                .into_iter()
                .map(
                    |(repo, rel, action, age_s, touches, add, rem, lines, agent, redacted)| {
                        mk_file(
                            now,
                            DemoFileSpec {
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
                            },
                        )
                    },
                )
                .collect();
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
                DemoFileSpec {
                    repo: "runepulse",
                    rel: "crates/pulse-ui/src/orbit/canvas.rs",
                    action: PulseAction::Edit,
                    age_s: 5,
                    touches: 4,
                    add: 120,
                    rem: 14,
                    lines: Some(240),
                    agent: None,
                    redacted: false,
                },
            )];
        }
        if let Some(cloud) = self.hosts.get_mut(2) {
            cloud.status = HostConnStatus::Offline;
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
}
