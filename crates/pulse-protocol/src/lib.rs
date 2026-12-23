use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 7742;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Working,
    Blocked,
    Done,
    Idle,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PulseAction {
    Edit,
    Create,
    Delete,
    Read,
    Search,
    BashOk,
    BashError,
}

impl PulseAction {
    pub const fn is_mutation(self) -> bool {
        matches!(self, Self::Edit | Self::Create | Self::Delete)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffBase {
    Session,
    Head,
    Turn,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub host: String,
    pub protocol_version: u32,
    pub uptime_secs: u64,
    pub active_agents: usize,
    pub blocked_agents: usize,
    pub watched_repos: usize,
    pub pitui_sockets: usize,
    pub herdr_core_connected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInfo {
    pub id: String,
    pub role: Option<String>,
    pub status: AgentStatus,
    pub active_tool: Option<String>,
    pub active_path: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub terminal_id: Option<String>,
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub harness: String,
    pub label: String,
    pub workspace: Option<String>,
    pub repo_root: Option<String>,
    pub status: AgentStatus,
    pub blocked_reason: Option<String>,
    pub active_tool: Option<String>,
    pub active_path: Option<String>,
    pub active_since_ms: Option<u64>,
    pub last_exit_code: Option<i32>,
    pub output_tail: Option<String>,
    #[serde(default)]
    pub subagents: Vec<SubagentInfo>,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub fg_pid: Option<u32>,
    #[serde(default)]
    pub bash_error_streak: u16,
    #[serde(default)]
    pub mutated_folders: u16,
    #[serde(default)]
    pub drifted_repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    pub root: String,
    pub name: String,
    pub branch: Option<String>,
    pub dirty_files: usize,
    pub last_activity_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineTouch {
    pub line_start: u32,
    pub line_end: u32,
    pub agent_id: String,
    pub agent_label: String,
    pub action: PulseAction,
    pub ts_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneLink {
    pub peer_path: String,
    pub shared_lines: u32,
    pub line_start: u32,
    pub peer_line_start: u32,
    #[serde(default)]
    pub is_stem_twin: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSignals {
    #[serde(default)]
    pub oscillating: bool,
    #[serde(default)]
    pub gutted_pct: u8,
    #[serde(default)]
    pub stub_count: u16,
    #[serde(default)]
    pub test_skips_added: u16,
    #[serde(default)]
    pub test_assertions_dropped: u16,
    #[serde(default)]
    pub escape_delta: u16,
    #[serde(default)]
    pub escape_tokens: Vec<String>,
    #[serde(default)]
    pub secret_leak_line: Option<u32>,
}

impl FileSignals {
    pub fn is_empty(&self) -> bool {
        !self.oscillating
            && self.gutted_pct == 0
            && self.stub_count == 0
            && self.test_skips_added == 0
            && self.test_assertions_dropped == 0
            && self.escape_delta == 0
            && self.secret_leak_line.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileNode {
    pub path: String,
    pub repo_root: String,
    pub rel_path: String,
    pub folder: String,
    pub filename: String,
    pub last_action: PulseAction,
    pub last_agent_id: Option<String>,
    pub last_agent_label: Option<String>,
    #[serde(default)]
    pub touching_agents: Vec<String>,
    pub git_status: Option<String>,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub redacted: bool,
    pub deleted: bool,
    pub first_seen_ms: u64,
    pub last_touched_ms: u64,
    pub last_mutated_ms: Option<u64>,
    pub touch_count: u32,
    pub last_line: Option<u32>,
    #[serde(default)]
    pub line_count: Option<u32>,
    #[serde(default)]
    pub baseline_line_count: Option<u32>,
    #[serde(default)]
    pub recent_mutations_3m: u16,
    #[serde(default)]
    pub thrash_score: u8,
    #[serde(default)]
    pub active_mutators: Vec<String>,
    #[serde(default)]
    pub clones: Vec<CloneLink>,
    #[serde(default)]
    pub signals: FileSignals,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub seq: u64,
    pub ts_ms: u64,
    pub agent_id: Option<String>,
    pub agent_label: Option<String>,
    pub subagent_id: Option<String>,
    pub action: PulseAction,
    pub path: Option<String>,
    pub repo_root: Option<String>,
    pub line_start: Option<u32>,
    pub line_end: Option<u32>,
    pub exit_code: Option<i32>,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotResponse {
    pub host: String,
    pub protocol_version: u32,
    pub server_time_ms: u64,
    pub seq: u64,
    pub agents: Vec<AgentInfo>,
    pub repos: Vec<RepoInfo>,
    pub files: Vec<FileNode>,
    pub timeline: Vec<TimelineEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Heartbeat {
        server_time_ms: u64,
        seq: u64,
    },
    AgentUpdate {
        seq: u64,
        agent: AgentInfo,
    },
    AgentRemoved {
        seq: u64,
        agent_id: String,
    },
    FilePulse {
        seq: u64,
        file: FileNode,
        event: TimelineEvent,
    },
    TimelinePulse {
        seq: u64,
        event: TimelineEvent,
    },
    BulkPulse {
        seq: u64,
        ts_ms: u64,
        repo_root: String,
        repo_name: String,
        file_count: usize,
        sample_paths: Vec<String>,
    },
    GitStats {
        seq: u64,
        repo: RepoInfo,
        files: Vec<FileNode>,
    },
    RepoAdded {
        seq: u64,
        repo: RepoInfo,
    },
    FilesPruned {
        seq: u64,
        paths: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInspectResponse {
    pub host: String,
    pub path: String,
    pub repo_root: Option<String>,
    pub rel_path: Option<String>,
    pub language: Option<String>,
    pub diff_base: DiffBase,
    pub has_preexisting_dirty: bool,
    pub redacted: bool,
    pub deleted: bool,
    pub binary: bool,
    pub truncated: bool,
    pub size_bytes: u64,
    pub content: Option<String>,
    pub unified_diff: Option<String>,
    pub lines_added: u32,
    pub lines_removed: u32,
    #[serde(default)]
    pub touches: Vec<LineTouch>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    pub rel_path: String,
    pub name: String,
    pub is_dir: bool,
    pub git_status: Option<String>,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub last_touched_ms: Option<u64>,
    pub last_action: Option<PulseAction>,
    pub redacted: bool,
    #[serde(default)]
    pub has_children: bool,
    #[serde(default)]
    pub line_count: Option<u32>,
    #[serde(default)]
    pub baseline_line_count: Option<u32>,
    #[serde(default)]
    pub clone_count: u16,
    #[serde(default, skip_serializing_if = "FileSignals::is_empty")]
    pub signals: FileSignals,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeResponse {
    pub host: String,
    pub root: String,
    pub entries: Vec<TreeEntry>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusRequest {
    pub terminal_id: Option<String>,
    pub pane_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusResponse {
    pub ok: bool,
    pub message: Option<String>,
}

/// NDJSON payload accepted on `/run/user/$UID/runepulse.sock` from external hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEvent {
    #[serde(default)]
    pub ts_ms: Option<u64>,
    #[serde(default)]
    pub terminal_id: Option<String>,
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// Reserved for parent-child session lineage from external hook emitters.
    #[serde(default)]
    pub parent_session: Option<String>,
    #[serde(default)]
    pub subagent_id: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub agent_label: Option<String>,
    pub action: PulseAction,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line_start: Option<u32>,
    #[serde(default)]
    pub line_end: Option<u32>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output_tail: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    /// Reserved for hook lifecycle phase (`pre` / `post`).
    #[serde(default)]
    pub phase: Option<String>,
}
