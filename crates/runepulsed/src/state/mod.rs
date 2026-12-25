mod agents;
mod baseline;
mod clones;
mod files;
mod repo;
mod signals;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use pulse_protocol::{
    AgentInfo, AgentStatus, FileNode, HealthResponse, LineTouch, PROTOCOL_VERSION, RepoInfo,
    SnapshotResponse, StreamEvent, TimelineEvent,
};
use tokio::sync::{RwLock, broadcast, mpsc};

use crate::config::DaemonConfig;
use crate::git::find_git_root;
use crate::security::PathJail;

pub use agents::{default_agent_info, merge_subagents_with_ttl};
pub use baseline::FileBaseline;
pub use files::{BULK_THRESHOLD, FilePulseInput};

pub(in crate::state) const MAX_TIMELINE: usize = 250;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default)]
pub(in crate::state) struct BulkWindow {
    pub(in crate::state) window_start_ms: u64,
    pub(in crate::state) paths: HashSet<String>,
    pub(in crate::state) emitted: bool,
}

pub(in crate::state) struct InnerState {
    pub(in crate::state) agents: HashMap<String, AgentInfo>,
    pub(in crate::state) repos: HashMap<String, RepoInfo>,
    pub(in crate::state) files: HashMap<String, FileNode>,
    pub(in crate::state) touches: HashMap<String, Vec<LineTouch>>,
    pub(in crate::state) timeline: VecDeque<TimelineEvent>,
    pub(in crate::state) baselines: baseline::BaselineCache,
    pub(in crate::state) dirty_paths: HashMap<String, HashSet<String>>,
    pub(in crate::state) untracked_paths: HashMap<String, HashSet<String>>,
    pub(in crate::state) git_initialized_repos: HashSet<String>,
    pub(in crate::state) seen_deleted_paths: HashMap<String, HashSet<String>>,
    pub(in crate::state) last_hook_ms: HashMap<String, u64>,
    pub(in crate::state) last_fs_mutation_ms: HashMap<String, u64>,
    pub(in crate::state) bulk_grace_until_ms: HashMap<String, u64>,
    pub(in crate::state) bulk_windows: HashMap<String, BulkWindow>,
    pub(in crate::state) mutation_times: HashMap<String, VecDeque<u64>>,
    pub(in crate::state) mutating_agents: HashMap<String, HashMap<String, u64>>,
    pub(in crate::state) agent_folders: HashMap<String, HashMap<String, u64>>,
    pub(in crate::state) clone_index: clones::CloneIndex,
    pub(in crate::state) content_hashes: HashMap<String, VecDeque<(u64, u64)>>,
    pub(in crate::state) test_assert_deltas: HashMap<String, HashMap<String, (i32, u64)>>,
    pub(in crate::state) pitui_sockets: usize,
    pub(in crate::state) herdr_core_connected: bool,
}

impl Default for InnerState {
    fn default() -> Self {
        Self {
            agents: HashMap::new(),
            repos: HashMap::new(),
            files: HashMap::new(),
            touches: HashMap::new(),
            timeline: VecDeque::with_capacity(MAX_TIMELINE),
            baselines: baseline::BaselineCache::default(),
            dirty_paths: HashMap::new(),
            untracked_paths: HashMap::new(),
            git_initialized_repos: HashSet::new(),
            seen_deleted_paths: HashMap::new(),
            last_hook_ms: HashMap::new(),
            last_fs_mutation_ms: HashMap::new(),
            bulk_grace_until_ms: HashMap::new(),
            bulk_windows: HashMap::new(),
            mutation_times: HashMap::new(),
            mutating_agents: HashMap::new(),
            agent_folders: HashMap::new(),
            clone_index: clones::CloneIndex::default(),
            content_hashes: HashMap::new(),
            test_assert_deltas: HashMap::new(),
            pitui_sockets: 0,
            herdr_core_connected: false,
        }
    }
}

pub struct AppState {
    pub config: DaemonConfig,
    pub jail: PathJail,
    pub started_at: Instant,
    seq: AtomicU64,
    inner: RwLock<InnerState>,
    broadcast_tx: broadcast::Sender<StreamEvent>,
    repo_watch_tx: mpsc::UnboundedSender<PathBuf>,
    git_refresh_tx: mpsc::UnboundedSender<PathBuf>,
}

impl AppState {
    pub fn new(
        config: DaemonConfig,
        repo_watch_tx: mpsc::UnboundedSender<PathBuf>,
        git_refresh_tx: mpsc::UnboundedSender<PathBuf>,
    ) -> Arc<Self> {
        let jail = PathJail::new(config.allowed_roots.clone());
        let (broadcast_tx, _) = broadcast::channel(512);
        Arc::new(Self {
            config,
            jail,
            started_at: Instant::now(),
            seq: AtomicU64::new(1),
            inner: RwLock::new(InnerState::default()),
            broadcast_tx,
            repo_watch_tx,
            git_refresh_tx,
        })
    }

    pub fn trigger_git_refresh(&self, path: &Path) {
        if let Some(root) = find_git_root(path) {
            let _ = self.git_refresh_tx.send(root);
        }
    }

    pub fn trigger_git_refresh_root(&self, root: PathBuf) {
        if let Some(git_root) = find_git_root(&root) {
            let _ = self.git_refresh_tx.send(git_root);
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<StreamEvent> {
        self.broadcast_tx.subscribe()
    }

    pub fn has_subscribers(&self) -> bool {
        self.broadcast_tx.receiver_count() > 0
    }

    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn emit(&self, ev: StreamEvent) {
        let _ = self.broadcast_tx.send(ev);
    }

    pub async fn set_pitui_sockets(&self, count: usize) {
        self.inner.write().await.pitui_sockets = count;
    }

    pub async fn set_herdr_connected(&self, connected: bool) {
        self.inner.write().await.herdr_core_connected = connected;
    }

    pub async fn health(&self) -> HealthResponse {
        let inner = self.inner.read().await;
        let active_agents = inner
            .agents
            .values()
            .filter(|a| matches!(a.status, AgentStatus::Working | AgentStatus::Blocked))
            .count();
        let blocked_agents = inner
            .agents
            .values()
            .filter(|a| a.status == AgentStatus::Blocked)
            .count();
        HealthResponse {
            host: self.config.host_name.clone(),
            protocol_version: PROTOCOL_VERSION,
            uptime_secs: self.started_at.elapsed().as_secs(),
            active_agents,
            blocked_agents,
            watched_repos: inner.repos.len(),
            pitui_sockets: inner.pitui_sockets,
            herdr_core_connected: inner.herdr_core_connected,
        }
    }

    pub async fn snapshot(&self) -> SnapshotResponse {
        let inner = self.inner.read().await;
        SnapshotResponse {
            host: self.config.host_name.clone(),
            protocol_version: PROTOCOL_VERSION,
            server_time_ms: now_ms(),
            seq: self.current_seq(),
            agents: inner.agents.values().cloned().collect(),
            repos: inner.repos.values().cloned().collect(),
            files: inner.files.values().cloned().collect(),
            timeline: inner.timeline.iter().cloned().collect(),
        }
    }

    pub async fn file_inspect_context(
        &self,
        path_str: &str,
    ) -> (Vec<LineTouch>, Option<FileBaseline>, bool) {
        let inner = self.inner.read().await;
        let touches = inner.touches.get(path_str).cloned().unwrap_or_default();
        let baseline = inner.baselines.get(path_str).cloned();
        let is_untracked = inner
            .files
            .get(path_str)
            .and_then(|f| f.git_status.as_deref())
            .is_some_and(|s| s.contains('?'))
            || inner
                .untracked_paths
                .values()
                .any(|set| set.contains(path_str));
        (touches, baseline, is_untracked)
    }

    pub async fn files_under_prefix(&self, root_str: &str) -> HashMap<String, FileNode> {
        let root_trim = root_str.trim_end_matches('/');
        let prefix = format!("{root_trim}/");
        let inner = self.inner.read().await;
        inner
            .files
            .iter()
            .filter(|(k, _)| k.as_str() == root_trim || k.starts_with(&prefix))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}
