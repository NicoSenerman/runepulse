mod beats;

use std::collections::VecDeque;

use pulse_protocol::{
    AgentInfo, AgentStatus, FileNode, FileSignals, PulseAction, RepoInfo, SubagentInfo,
    TimelineEvent,
};

use crate::hosts::HostConfig;
use crate::theme::MonokaiVariant;

use super::{AppState, HostConnStatus, HostRuntime, SelectedHost, now_ms};

pub(super) struct StoryFileSpec<'a> {
    pub repo: &'a str,
    pub rel: &'a str,
    pub action: PulseAction,
    pub age_s: u64,
    pub touches: u32,
    pub add: u32,
    pub rem: u32,
    pub lines: Option<u32>,
    pub baseline: Option<u32>,
    pub agent: Option<(&'a str, &'a str)>,
    pub redacted: bool,
}

pub(super) fn story_file(now: u64, spec: StoryFileSpec<'_>) -> FileNode {
    let StoryFileSpec {
        repo,
        rel,
        action,
        age_s,
        touches,
        add,
        rem,
        lines,
        baseline,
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

pub(super) fn story_repo(now: u64, name: &str, branch: &str, dirty: usize) -> RepoInfo {
    RepoInfo {
        root: format!("/workspace/{name}"),
        name: name.into(),
        branch: Some(branch.into()),
        dirty_files: dirty,
        last_activity_ms: now,
    }
}

pub(super) struct TimelineEntrySpec<'a> {
    pub agent: (&'a str, &'a str),
    pub action: PulseAction,
    pub repo: &'a str,
    pub rel: Option<&'a str>,
    pub exit_code: Option<i32>,
    pub summary: &'a str,
}

pub(super) fn push_timeline(host: &mut HostRuntime, now: u64, spec: TimelineEntrySpec<'_>) {
    let seq = host.timeline.back().map_or(1, |e| e.seq + 1);
    host.timeline.push_back(TimelineEvent {
        seq,
        ts_ms: now,
        agent_id: Some(spec.agent.0.into()),
        agent_label: Some(spec.agent.1.into()),
        subagent_id: None,
        action: spec.action,
        path: spec.rel.map(|r| format!("/workspace/{}/{r}", spec.repo)),
        repo_root: Some(format!("/workspace/{}", spec.repo)),
        line_start: Some(42),
        line_end: Some(68),
        exit_code: spec.exit_code,
        summary: spec.summary.into(),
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
}
