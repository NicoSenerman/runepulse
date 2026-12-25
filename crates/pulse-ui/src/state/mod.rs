pub mod fixtures;
pub mod folder_explorer;
pub mod folder_index;
pub mod inspector_state;
pub mod milestones;
pub mod reducers;
pub mod selectors;
pub mod story;
pub mod viewport;

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode, RepoInfo, TimelineEvent};
use rune::Tx;
use rune_kit::diff::DiffMode;

use crate::hosts::{HostConfig, WorkerCmd, load_hosts_config};
use crate::orbit::camera::OrbitCamera;
use crate::theme::{Palette, ThemeConfig};

pub use folder_explorer::{
    DEFAULT_EXPLORER_SPLIT_H, DEFAULT_EXPLORER_SPLIT_V, EXPLORER_ROOT_DEPTH, EXPLORER_SUBDIR_DEPTH,
    FolderInspectorState,
};
pub use folder_index::{
    ChangedFilter, ExplorerFileMeta, ExplorerLens, FolderRollup, RefactoredKind, RepoExplorerIndex,
    is_doc_file,
};
pub use inspector_state::{
    AgentPopoverState, FileInspectorState, FileViewTab, InspectorFallbacks, InspectorState,
    TreeInspectUpdate,
};
pub use milestones::{ArchMilestone, AwaySummary, MilestoneKind};
pub use viewport::{DockMode, ScreenClass, ViewportProfile};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostConnStatus {
    Connecting,
    Connected,
    Reconnecting,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectedHost {
    One(usize),
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewMode {
    Constellation,
    Agents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StageFilter {
    All,
    EditsOnly,
    LargeFiles,
}

pub struct HostRuntime {
    pub config: HostConfig,
    pub status: HostConnStatus,
    pub agents: Vec<AgentInfo>,
    pub repos: Vec<RepoInfo>,
    pub files: Vec<FileNode>,
    pub timeline: VecDeque<TimelineEvent>,
    pub bulk_notices: HashMap<String, (usize, u64)>,
    pub camera: OrbitCamera,
    pub last_event_ms: u64,
}

impl HostRuntime {
    pub fn new(config: HostConfig) -> Self {
        Self {
            config,
            status: HostConnStatus::Connecting,
            agents: Vec::new(),
            repos: Vec::new(),
            files: Vec::new(),
            timeline: VecDeque::with_capacity(250),
            bulk_notices: HashMap::new(),
            camera: OrbitCamera::new(),
            last_event_ms: 0,
        }
    }

    pub fn active_agent_count(&self) -> usize {
        self.agents
            .iter()
            .filter(|a| matches!(a.status, AgentStatus::Working | AgentStatus::Blocked))
            .count()
    }

    pub fn blocked_or_error_count(&self) -> usize {
        self.agents
            .iter()
            .filter(|a| {
                a.status == AgentStatus::Blocked
                    || a.bash_error_streak > 0
                    || (a.status == AgentStatus::Working
                        && a.last_exit_code.is_some_and(|c| c != 0))
            })
            .count()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RepoDragMotion {
    pub dragging: bool,
    /// True once pointer drag exceeded the 3px deadzone (separates clicks from drags).
    pub moved: bool,
    /// Smoothed screen-space pointer velocity in logical points/sec.
    pub vel: [f32; 2],
    /// Release timestamp so bouncy orb settle springs stay active until settled.
    pub released_ms: Option<u64>,
}

/// Saved manual placement for an orb inside its repo well, stored in normalized
/// well-center-relative coordinates `[(x - well_cx) / base_r, (y - well_cy) / base_r]`
/// so organized clusters survive live `FilePulse` repacks and docked-inspector resizes.
#[derive(Clone, Copy, Debug)]
pub struct OrbPlacement {
    pub rel: [f32; 2],
    /// True for orbs the user explicitly dragged or reeled in via rubber-band clone bonds;
    /// false for bystanders merely parted aside.
    pub organized: bool,
}

/// Live elastic drag state for pulling an individual file orb + its rubber-band clone cluster.
#[derive(Clone, Debug)]
pub struct OrbDragState {
    pub host_id: String,
    pub repo_root: String,
    pub path: String,
    pub dragging: bool,
    pub moved: bool,
    pub vel: [f32; 2],
    pub last_step_ms: u64,
    pub origin_placements: HashMap<String, OrbPlacement>,
    pub cluster_paths: Vec<String>,
    pub edge_tension: HashMap<(String, String), f32>,
    /// Live per-orb momentum velocities `(file_path -> [vx, vy] world px/s)` for elastic rubber-band physics.
    pub orb_vel: HashMap<String, [f32; 2]>,
    /// Peak elastic tension `[0..1]` at release used to scale Rune rebound spring bounce.
    pub release_tension: f32,
    pub released_ms: Option<u64>,
    /// Shared Rune shader clock `tx.t() as f32` at release for smooth GPU tension decay.
    pub released_t: Option<f32>,
}

impl OrbDragState {
    pub fn tension_for_pair(&self, a: &str, b: &str) -> f32 {
        let key = if a <= b {
            (a.to_string(), b.to_string())
        } else {
            (b.to_string(), a.to_string())
        };
        self.edge_tension.get(&key).copied().unwrap_or(0.0)
    }

    pub fn max_tension_for(&self, path: &str) -> f32 {
        self.edge_tension
            .iter()
            .filter_map(|((a, b), &t)| (a == path || b == path).then_some(t))
            .fold(0.0_f32, f32::max)
    }
}

pub struct AppState {
    pub hosts: Vec<HostRuntime>,
    pub all_camera: OrbitCamera,
    pub selected_host: SelectedHost,
    pub view_mode: ViewMode,
    pub filter: StageFilter,
    pub theme: ThemeConfig,
    pub reduced_motion: bool,
    pub frozen: bool,
    pub docked_split: bool,
    pub preferred_diff_mode: DiffMode,
    pub split_ratio_h: f32,
    pub split_ratio_v: f32,
    pub hovered_agents: Option<(String, Vec<String>)>,
    pub hovered_file: Option<(String, String)>,
    pub focused_repo: Option<(String, String)>,
    /// Per-repo manual drag offsets `(host_id, repo_root) -> [dx, dy]` in canvas world points.
    pub repo_offsets: HashMap<(String, String), [f32; 2]>,
    /// Live drag velocity & post-release wobble state for jelly bubble physics.
    pub repo_drag_motion: HashMap<(String, String), RepoDragMotion>,
    /// Per-file manual orb placements `(host_id, file_path) -> OrbPlacement` in normalized well coords.
    pub orb_offsets: HashMap<(String, String), OrbPlacement>,
    /// Active / recently-released file orb rubber-band drag state.
    pub orb_drag: Option<OrbDragState>,
    pub help_open: bool,
    pub spotlight_away: bool,
    pub last_interaction_ms: u64,
    pub milestones: Vec<ArchMilestone>,
    pub nudge_copied_ms: Option<u64>,
    /// Bumped on 1Hz cooldown ticks while hot orbs exist so Rune redraws cooling curves.
    pub tick_epoch: u64,
    pub cooldown_ticks: u64,
    pub inspector: Option<InspectorState>,
    pub next_explorer_gen: u64,
    pub fallbacks: InspectorFallbacks,
    pub viewport: [f32; 2],
    pub stage_size: [f32; 2],
    pub cmd_tx: Option<mpsc::Sender<WorkerCmd>>,
    pub story_step: Option<u8>,
}

impl AppState {
    pub fn new_live() -> Self {
        let cfg = load_hosts_config();
        let default_idx = cfg
            .hosts
            .iter()
            .position(|h| h.id == cfg.default_host)
            .unwrap_or(0);
        let hosts = cfg.hosts.into_iter().map(HostRuntime::new).collect();
        let theme = if rune::is_headless() {
            ThemeConfig::default()
        } else {
            ThemeConfig::load_from_system()
        };
        let preferred_diff_mode = if rune::is_headless() {
            DiffMode::Split
        } else {
            load_preferred_diff_mode()
        };
        Self {
            hosts,
            all_camera: OrbitCamera::new(),
            selected_host: SelectedHost::One(default_idx),
            view_mode: ViewMode::Constellation,
            filter: StageFilter::All,
            theme,
            reduced_motion: false,
            frozen: false,
            docked_split: true,
            preferred_diff_mode,
            split_ratio_h: 0.54,
            split_ratio_v: 0.46,
            hovered_agents: None,
            hovered_file: None,
            focused_repo: None,
            repo_offsets: HashMap::new(),
            repo_drag_motion: HashMap::new(),
            orb_offsets: HashMap::new(),
            orb_drag: None,
            help_open: false,
            spotlight_away: false,
            last_interaction_ms: now_ms(),
            milestones: Vec::new(),
            nudge_copied_ms: None,
            tick_epoch: 0,
            cooldown_ticks: 0,
            inspector: None,
            next_explorer_gen: 0,
            fallbacks: InspectorFallbacks::new(),
            viewport: [1280.0, 820.0],
            stage_size: [1280.0, 720.0],
            cmd_tx: None,
            story_step: None,
        }
    }

    pub fn palette(&self) -> Palette {
        Palette::from_config(self.theme)
    }

    pub fn viewport_profile(&self) -> ViewportProfile {
        ViewportProfile::from_size(self.viewport)
    }

    pub fn is_narrow(&self) -> bool {
        self.viewport_profile().compact_hud
    }

    pub fn can_dock_split(&self) -> bool {
        self.viewport_profile().can_dock_split()
    }

    pub fn host_index(&self, host_id: &str) -> Option<usize> {
        self.hosts.iter().position(|h| h.config.id == host_id)
    }

    pub fn send_cmd(&self, cmd: WorkerCmd) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(cmd);
        }
    }

    pub fn active_camera(&self) -> &OrbitCamera {
        match self.selected_host {
            SelectedHost::One(idx) => self
                .hosts
                .get(idx)
                .map(|h| &h.camera)
                .unwrap_or(&self.all_camera),
            SelectedHost::All => &self.all_camera,
        }
    }

    pub fn active_camera_mut(&mut self) -> &mut OrbitCamera {
        match self.selected_host {
            SelectedHost::One(idx) => self
                .hosts
                .get_mut(idx)
                .map(|h| &mut h.camera)
                .unwrap_or(&mut self.all_camera),
            SelectedHost::All => &mut self.all_camera,
        }
    }

    pub fn zoom_active_by(&mut self, factor: f32, tx: &mut Tx) {
        self.active_camera_mut().zoom_by(factor, tx);
    }

    pub fn reset_active_zoom(&mut self, _tx: &mut Tx) {
        let host_filter = match self.selected_host {
            SelectedHost::One(idx) => self.hosts.get(idx).map(|h| h.config.id.clone()),
            SelectedHost::All => None,
        };
        if let Some(hid) = host_filter {
            self.repo_offsets.retain(|(h, _), _| h != &hid);
            self.repo_drag_motion.retain(|(h, _), _| h != &hid);
            self.orb_offsets.retain(|(h, _), _| h != &hid);
            if self.orb_drag.as_ref().is_some_and(|d| d.host_id == hid) {
                self.orb_drag = None;
            }
        } else {
            self.repo_offsets.clear();
            self.repo_drag_motion.clear();
            self.orb_offsets.clear();
            self.orb_drag = None;
        }
        self.active_camera_mut().reset();
    }

    /// Springs all manually pulled orbs inside a single repo back to their natural packed positions.
    pub fn reset_repo_orb_offsets(&mut self, host_id: &str, repo_root: &str, tx: &mut Tx) {
        let paths: Vec<String> = self
            .host_index(host_id)
            .map(|idx| {
                self.hosts[idx]
                    .files
                    .iter()
                    .filter(|f| f.repo_root == repo_root)
                    .map(|f| f.path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let path_set: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
        self.orb_offsets
            .retain(|(h, p), _| !(h == host_id && path_set.contains(p.as_str())));
        self.touch_interaction();
        if self.reduced_motion {
            self.orb_drag = None;
            tx.instant();
        } else {
            let now = now_ms();
            self.orb_drag = Some(OrbDragState {
                host_id: host_id.to_string(),
                repo_root: repo_root.to_string(),
                path: String::new(),
                dragging: false,
                moved: false,
                vel: [0.0, 0.0],
                last_step_ms: now,
                origin_placements: HashMap::new(),
                // Keep `cluster_paths` empty on Tidy reset so all orbs spring home smoothly
                // without falsely flashing violet clone-selection rings on every file.
                cluster_paths: Vec::new(),
                edge_tension: HashMap::new(),
                orb_vel: HashMap::new(),
                release_tension: 0.18,
                released_ms: Some(now),
                released_t: Some(tx.t() as f32),
            });
            tx.animated();
        }
    }

    pub fn set_preferred_diff_mode(&mut self, mode: DiffMode) {
        self.preferred_diff_mode = mode;
        if !cfg!(test) && !rune::is_headless() {
            save_preferred_diff_mode(mode);
        }
    }
}

fn prefs_toml_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(std::path::PathBuf::from(home).join(".config/runepulse/prefs.toml"))
}

fn load_preferred_diff_mode() -> DiffMode {
    let Some(path) = prefs_toml_path() else {
        return DiffMode::Split;
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return DiffMode::Split;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("diff_mode")
            && let Some((_, val)) = rest.split_once('=')
        {
            let v = val.trim().trim_matches(|c| c == '"' || c == '\'');
            if v.eq_ignore_ascii_case("unified") {
                return DiffMode::Unified;
            }
            if v.eq_ignore_ascii_case("split") {
                return DiffMode::Split;
            }
        }
    }
    DiffMode::Split
}

fn save_preferred_diff_mode(mode: DiffMode) {
    let Some(path) = prefs_toml_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let val = match mode {
        DiffMode::Unified => "unified",
        DiffMode::Split => "split",
    };
    let _ = std::fs::write(path, format!("diff_mode = \"{val}\"\n"));
}
