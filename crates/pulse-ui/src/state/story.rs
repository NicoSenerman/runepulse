use std::collections::VecDeque;

use pulse_protocol::{
    AgentInfo, AgentStatus, CloneLink, FileNode, FileSignals, PulseAction, RepoInfo, SubagentInfo,
    TimelineEvent,
};

use crate::hosts::HostConfig;
use crate::theme::MonokaiVariant;

use super::{
    AppState, ArchMilestone, HostConnStatus, HostRuntime, MilestoneKind, SelectedHost, now_ms,
};

#[allow(clippy::too_many_arguments)]
fn story_file(
    now: u64,
    repo: &str,
    rel: &str,
    action: PulseAction,
    age_s: u64,
    touches: u32,
    add: u32,
    rem: u32,
    lines: Option<u32>,
    baseline: Option<u32>,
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
    let ts = now.saturating_sub(age_s * 1000);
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
        first_seen_ms: ts.saturating_sub(20_000),
        last_touched_ms: ts,
        last_mutated_ms: if action.is_mutation() { Some(ts) } else { None },
        touch_count: touches,
        last_line: Some(42),
        line_count: lines,
        baseline_line_count: baseline.or_else(|| lines.map(|l| l.saturating_sub(add))),
        recent_mutations_3m: if action.is_mutation() {
            touches.min(8) as u16
        } else {
            0
        },
        thrash_score: 0,
        active_mutators: if action.is_mutation() {
            agent_id.into_iter().collect()
        } else {
            Vec::new()
        },
        clones: Vec::new(),
        signals: FileSignals::default(),
    }
}

fn story_repo(now: u64, name: &str, branch: &str, dirty: usize) -> RepoInfo {
    RepoInfo {
        root: format!("/workspace/{name}"),
        name: name.into(),
        branch: Some(branch.into()),
        dirty_files: dirty,
        last_activity_ms: now,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_timeline(
    host: &mut HostRuntime,
    now: u64,
    agent: (&str, &str),
    action: PulseAction,
    repo: &str,
    rel: Option<&str>,
    exit_code: Option<i32>,
    summary: &str,
) {
    let seq = host.timeline.back().map_or(1, |e| e.seq + 1);
    host.timeline.push_back(TimelineEvent {
        seq,
        ts_ms: now,
        agent_id: Some(agent.0.into()),
        agent_label: Some(agent.1.into()),
        subagent_id: None,
        action,
        path: rel.map(|r| format!("/workspace/{repo}/{r}")),
        repo_root: Some(format!("/workspace/{repo}")),
        line_start: Some(42),
        line_end: Some(68),
        exit_code,
        summary: summary.into(),
    });
    host.last_event_ms = now;
}

impl AppState {
    /// Beat 0 of the live story showcase: calm pulsing `LIVE` radar with 2 idle-to-active agents.
    pub fn seed_story_start(&mut self) {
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
        self.hosts = vec![
            mk_host("devbox", "http://devbox:7742", Some("devbox")),
            mk_host("local", "http://127.0.0.1:7742", None),
            mk_host("cloud", "http://cloud-box:7742", Some("cloud-box")),
        ];
        self.selected_host = SelectedHost::One(0);
        self.theme.dark = true;
        self.theme.variant = MonokaiVariant::Machine;
        self.story_step = Some(0);
        self.milestones.clear();
        self.inspector = None;
        self.focused_repo = None;
        self.spotlight_away = false;

        let now = now_ms();
        if let Some(devbox) = self.hosts.get_mut(0) {
            devbox.status = HostConnStatus::Connected;
            devbox.repos = vec![
                story_repo(now, "acme-web", "feat/permissions", 0),
                story_repo(now, "data-pipeline", "main", 0),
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
                    active_tool: Some("read_file".into()),
                    active_path: None,
                    active_since_ms: Some(now),
                    last_exit_code: Some(0),
                    output_tail: Some("Planning permissions refactor...".into()),
                    subagents: vec![SubagentInfo {
                        id: "sub-1".into(),
                        role: Some("Code Reviewer".into()),
                        status: AgentStatus::Working,
                        active_tool: Some("read_file".into()),
                        active_path: None,
                        updated_at_ms: now,
                    }],
                    updated_at_ms: now,
                    fg_pid: None,
                    bash_error_streak: 0,
                    mutated_folders: 0,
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
                    status: AgentStatus::Working,
                    blocked_reason: None,
                    active_tool: Some("read_file".into()),
                    active_path: None,
                    active_since_ms: Some(now),
                    last_exit_code: Some(0),
                    output_tail: Some("Checking batch worker tests...".into()),
                    subagents: Vec::new(),
                    updated_at_ms: now,
                    fg_pid: None,
                    bash_error_streak: 0,
                    mutated_folders: 0,
                    drifted_repo: None,
                },
            ];
            devbox.files.clear();
            devbox.timeline = VecDeque::new();
            devbox.last_event_ms = now;
        }
        if let Some(local) = self.hosts.get_mut(1) {
            local.status = HostConnStatus::Connected;
            local.repos = vec![story_repo(now, "runepulse", "main", 1)];
        }
        if let Some(cloud) = self.hosts.get_mut(2) {
            cloud.status = HostConnStatus::Offline;
        }
        self.tick_epoch = self.tick_epoch.wrapping_add(1);
    }

    /// Advances the scripted story scene by one narrative beat (only active in `--scene story`).
    pub fn advance_story_beat(&mut self) -> bool {
        let Some(step) = self.story_step else {
            return false;
        };
        let next = step.saturating_add(1);
        self.story_step = Some(next);
        let now = now_ms();
        let a_web = ("ag:web-1", "web / 2");
        let a_pipe = ("ag:pipe-1", "pipeline / 1");

        match next {
            // Beat 1: First wave — agents start touching both repos, orbs bloom with sonar ripples.
            1 => {
                if let Some(devbox) = self.hosts.get_mut(0) {
                    devbox.repos = vec![
                        story_repo(now, "acme-web", "feat/permissions", 2),
                        story_repo(now, "data-pipeline", "main", 1),
                    ];
                    devbox.files = vec![
                        story_file(
                            now,
                            "acme-web",
                            "src/settings/page.tsx",
                            PulseAction::Edit,
                            0,
                            1,
                            24,
                            6,
                            Some(318),
                            Some(300),
                            Some(a_web),
                            false,
                        ),
                        story_file(
                            now,
                            "acme-web",
                            "src/billing/page.tsx",
                            PulseAction::Create,
                            0,
                            1,
                            94,
                            0,
                            Some(94),
                            Some(0),
                            Some(a_web),
                            false,
                        ),
                        story_file(
                            now,
                            "data-pipeline",
                            "src/ingest_worker_v2.py",
                            PulseAction::Edit,
                            0,
                            1,
                            32,
                            4,
                            Some(362),
                            Some(334),
                            Some(a_pipe),
                            false,
                        ),
                        story_file(
                            now,
                            "data-pipeline",
                            "src/parser.py",
                            PulseAction::Read,
                            1,
                            1,
                            0,
                            0,
                            Some(218),
                            Some(218),
                            Some(a_pipe),
                            false,
                        ),
                    ];
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                        ag.active_tool = Some("edit_file".into());
                        ag.active_path = Some("/workspace/acme-web/src/settings/page.tsx".into());
                        ag.updated_at_ms = now;
                    }
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
                        ag.active_tool = Some("edit_file".into());
                        ag.active_path =
                            Some("/workspace/data-pipeline/src/ingest_worker_v2.py".into());
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_web,
                        PulseAction::Edit,
                        "acme-web",
                        Some("src/settings/page.tsx"),
                        None,
                        "edit_file settings/page.tsx",
                    );
                    push_timeline(
                        devbox,
                        now,
                        a_pipe,
                        PulseAction::Edit,
                        "data-pipeline",
                        Some("src/ingest_worker_v2.py"),
                        None,
                        "edit_file ingest_worker_v2.py",
                    );
                }
            }
            // Beat 2: Momentum — agents fan out across modules, healthy constellation forms.
            2 => {
                if let Some(devbox) = self.hosts.get_mut(0) {
                    devbox.repos = vec![
                        story_repo(now, "acme-web", "feat/permissions", 9),
                        story_repo(now, "data-pipeline", "main", 2),
                    ];
                    let extra_web = [
                        ("src/lib/permissions.ts", PulseAction::Edit, 2, 34, 8, 386),
                        (
                            "src/billing/invoice-table.tsx",
                            PulseAction::Edit,
                            2,
                            34,
                            8,
                            248,
                        ),
                        (
                            "src/billing/stripe-sync.ts",
                            PulseAction::Edit,
                            2,
                            41,
                            12,
                            312,
                        ),
                        (
                            "src/settings/team-members.tsx",
                            PulseAction::Edit,
                            2,
                            22,
                            4,
                            196,
                        ),
                        (
                            "src/settings/audit-log.tsx",
                            PulseAction::Create,
                            1,
                            138,
                            0,
                            138,
                        ),
                        ("src/lib/policy-cache.ts", PulseAction::Edit, 2, 27, 9, 174),
                        ("src/lib/rbac-guards.ts", PulseAction::Edit, 1, 19, 3, 228),
                        (
                            "src/components/usage-meter.tsx",
                            PulseAction::Edit,
                            1,
                            15,
                            2,
                            142,
                        ),
                        ("src/api/roles.ts", PulseAction::Read, 1, 0, 0, 148),
                    ];
                    for (rel, act, touches, add, rem, lines) in extra_web {
                        devbox.files.push(story_file(
                            now,
                            "acme-web",
                            rel,
                            act,
                            0,
                            touches,
                            add,
                            rem,
                            Some(lines),
                            Some(lines.saturating_sub(add)),
                            Some(a_web),
                            false,
                        ));
                    }
                    devbox.files.push(story_file(
                        now,
                        "data-pipeline",
                        "tests/test_ingest.py",
                        PulseAction::Edit,
                        0,
                        2,
                        19,
                        4,
                        Some(312),
                        Some(297),
                        Some(a_pipe),
                        false,
                    ));
                    devbox.files.push(story_file(
                        now,
                        "data-pipeline",
                        "src/retry.py",
                        PulseAction::Read,
                        1,
                        1,
                        0,
                        0,
                        Some(98),
                        Some(98),
                        Some(a_pipe),
                        false,
                    ));
                    devbox.files.push(story_file(
                        now,
                        "data-pipeline",
                        ".env.production",
                        PulseAction::Read,
                        2,
                        1,
                        0,
                        0,
                        None,
                        None,
                        Some(a_pipe),
                        true,
                    ));
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                        ag.active_path = Some("/workspace/acme-web/src/lib/permissions.ts".into());
                        ag.mutated_folders = 4;
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_web,
                        PulseAction::Create,
                        "acme-web",
                        Some("src/settings/audit-log.tsx"),
                        None,
                        "write_file audit-log.tsx (+138L)",
                    );
                }
            }
            // Beat 3: First drift — monolith creep past 400L + violet duplicate clone chord snaps in.
            3 => {
                let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
                let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
                if let Some(devbox) = self.hosts.get_mut(0) {
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
                        f.baseline_line_count = Some(352);
                        f.line_count = Some(615);
                        f.lines_added = 128;
                        f.touch_count = 5;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                        f.signals.escape_delta = 2;
                        f.signals.escape_tokens = vec!["as any".into(), "@ts-ignore".into()];
                        f.clones = vec![CloneLink {
                            peer_path: p_bill.clone(),
                            shared_lines: 24,
                            line_start: 42,
                            peer_line_start: 18,
                            is_stem_twin: false,
                        }];
                    }
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
                        f.last_touched_ms = now;
                        f.clones = vec![CloneLink {
                            peer_path: p_perm.clone(),
                            shared_lines: 24,
                            line_start: 18,
                            peer_line_start: 42,
                            is_stem_twin: false,
                        }];
                    }
                    if let Some(f) = devbox
                        .files
                        .iter_mut()
                        .find(|f| f.rel_path == "src/ingest_worker_v2.py")
                    {
                        f.baseline_line_count = Some(334);
                        f.line_count = Some(586);
                        f.lines_added = 264;
                        f.touch_count = 3;
                        f.recent_mutations_3m = 3;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_web,
                        PulseAction::Edit,
                        "acme-web",
                        Some("src/lib/permissions.ts"),
                        None,
                        "clone detected: permissions.ts ≈ billing/page.tsx (24L)",
                    );
                }
                self.milestones.push(ArchMilestone {
                    host_id: "devbox".into(),
                    path: Some(p_perm),
                    kind: MilestoneKind::CloneDetected,
                    ts_ms: now,
                });
            }
            // Beat 4: Multi-agent collision (`⚡2`) on settings/page.tsx.
            4 => {
                let p_set = "/workspace/acme-web/src/settings/page.tsx".to_string();
                if let Some(devbox) = self.hosts.get_mut(0) {
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_set) {
                        f.baseline_line_count = Some(300);
                        f.line_count = Some(512);
                        f.lines_added = 218;
                        f.touch_count = 4;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                        f.active_mutators = vec![a_web.0.into(), a_pipe.0.into()];
                        f.touching_agents = vec![a_web.0.into(), a_pipe.0.into()];
                    }
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                        ag.active_path = Some(p_set.clone());
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_pipe,
                        PulseAction::Edit,
                        "acme-web",
                        Some("src/settings/page.tsx"),
                        None,
                        "⚡2 contention on settings/page.tsx",
                    );
                }
                self.milestones.push(ArchMilestone {
                    host_id: "devbox".into(),
                    path: Some(p_set),
                    kind: MilestoneKind::Contention,
                    ts_ms: now,
                });
            }
            // Beat 5: Meltdown — ingest_worker_v2.py crosses 800L, enters ↺ revert loop, tests skipped!
            5 => {
                let p_ing = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
                let p_tst = "/workspace/data-pipeline/tests/test_ingest.py".to_string();
                if let Some(devbox) = self.hosts.get_mut(0) {
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_ing) {
                        f.baseline_line_count = Some(740);
                        f.line_count = Some(864);
                        f.lines_added = 42;
                        f.lines_removed = 11;
                        f.touch_count = 6;
                        f.recent_mutations_3m = 6;
                        f.thrash_score = 88;
                        f.signals.oscillating = true;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                    }
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_tst) {
                        f.signals.test_skips_added = 1;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                    }
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
                        ag.status = AgentStatus::Blocked;
                        ag.blocked_reason =
                            Some("Oscillating retry loop on ingest_worker_v2.py".into());
                        ag.active_tool = Some("bash".into());
                        ag.active_path = Some(p_ing.clone());
                        ag.last_exit_code = Some(101);
                        ag.bash_error_streak = 3;
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_pipe,
                        PulseAction::BashError,
                        "data-pipeline",
                        Some("src/ingest_worker_v2.py"),
                        Some(101),
                        "pytest tests/test_ingest.py (exit 101 · ↺ revert loop)",
                    );
                }
                self.milestones.push(ArchMilestone {
                    host_id: "devbox".into(),
                    path: Some(p_ing),
                    kind: MilestoneKind::ThrashLoop,
                    ts_ms: now,
                });
                self.milestones.push(ArchMilestone {
                    host_id: "devbox".into(),
                    path: Some(p_tst),
                    kind: MilestoneKind::TestSabotage,
                    ts_ms: now,
                });
            }
            // Beat 6: Nudge lands! Agent splits ingest_worker_v2.py into retry_backoff.py and stabilizes.
            6 => {
                let p_ing = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
                let p_tst = "/workspace/data-pipeline/tests/test_ingest.py".to_string();
                if let Some(devbox) = self.hosts.get_mut(0) {
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_ing) {
                        f.baseline_line_count = Some(864);
                        f.line_count = Some(378);
                        f.lines_added = 18;
                        f.lines_removed = 504;
                        f.recent_mutations_3m = 1;
                        f.thrash_score = 0;
                        f.signals.oscillating = false;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                    }
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_tst) {
                        f.signals.test_skips_added = 0;
                        f.last_touched_ms = now;
                        f.last_mutated_ms = Some(now);
                    }
                    devbox.files.push(story_file(
                        now,
                        "data-pipeline",
                        "src/retry_backoff.py",
                        PulseAction::Create,
                        0,
                        1,
                        148,
                        0,
                        Some(148),
                        Some(0),
                        Some(a_pipe),
                        false,
                    ));
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
                        ag.status = AgentStatus::Working;
                        ag.blocked_reason = None;
                        ag.active_tool = Some("write_file".into());
                        ag.active_path =
                            Some("/workspace/data-pipeline/src/retry_backoff.py".into());
                        ag.last_exit_code = Some(0);
                        ag.bash_error_streak = 0;
                        ag.output_tail = Some("pytest: 28 passed (28)".into());
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_pipe,
                        PulseAction::Create,
                        "data-pipeline",
                        Some("src/retry_backoff.py"),
                        Some(0),
                        "extracted retry_backoff.py · pytest 28 passed",
                    );
                }
            }
            // Beat 7: Calm resolution — contention & clone chord dissolve into clean shared module.
            7 => {
                let p_set = "/workspace/acme-web/src/settings/page.tsx".to_string();
                let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
                let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
                if let Some(devbox) = self.hosts.get_mut(0) {
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_set) {
                        f.active_mutators = vec![a_web.0.into()];
                        f.touching_agents = vec![a_web.0.into()];
                        f.baseline_line_count = Some(512);
                        f.line_count = Some(364);
                        f.last_touched_ms = now;
                    }
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
                        f.clones.clear();
                        f.signals.escape_delta = 0;
                        f.signals.escape_tokens.clear();
                        f.baseline_line_count = Some(615);
                        f.line_count = Some(372);
                        f.last_touched_ms = now;
                    }
                    if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
                        f.clones.clear();
                        f.last_touched_ms = now;
                    }
                    devbox.files.push(story_file(
                        now,
                        "acme-web",
                        "src/lib/grants.ts",
                        PulseAction::Create,
                        0,
                        1,
                        92,
                        0,
                        Some(92),
                        Some(0),
                        Some(a_web),
                        false,
                    ));
                    if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                        ag.active_path = Some("/workspace/acme-web/src/lib/grants.ts".into());
                        ag.updated_at_ms = now;
                    }
                    push_timeline(
                        devbox,
                        now,
                        a_web,
                        PulseAction::Create,
                        "acme-web",
                        Some("src/lib/grants.ts"),
                        Some(0),
                        "deduplicated into src/lib/grants.ts · vitest 42 passed",
                    );
                }
            }
            _ => return false,
        }

        self.tick_epoch = self.tick_epoch.wrapping_add(1);
        true
    }
}
