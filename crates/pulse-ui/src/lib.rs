pub mod format;
pub mod hosts;
pub mod inspector;
pub mod keymap;
pub mod orbit;
pub mod shaders;
pub mod state;
pub mod theme;
pub mod views;
pub mod widgets;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rune::{App, AppSpec, Cursor, Cx, El, col, el};
use rune_kit::SplitPane;

use crate::hosts::{load_hosts_config, spawn_network_workers};
use crate::inspector::{build_docked_inspector, build_inspector_overlay};
use crate::keymap::handle_global_key;
use crate::state::fixtures::SNAPSHOT_SCENES;
use crate::state::{AppState, DockMode};
use crate::views::bottom_bar::build_bottom_bar;
use crate::views::help_overlay::build_help_overlay;
use crate::views::hud::build_hud;
use crate::views::stage::build_stage;

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    cx.press_cursor(Cursor::Pointer);
    let pal = s.palette();
    let kit = pal.cached_kit(s.theme);

    let (win_w, win_h) = cx.window_size();
    let effective_vp = if win_w > 0.0 && win_h > 0.0 {
        [win_w, win_h]
    } else {
        s.viewport
    };
    let reduced_motion = s.reduced_motion || cx.system_reduced_motion();

    let hud_ver = compute_hud_version(s, effective_vp);
    let hud = rune::memo("top-hud", hud_ver, || build_hud(s, &pal, effective_vp));
    let main_stage = build_stage(s, &pal, effective_vp, reduced_motion);
    let bottom_ver = compute_bottom_version(s, effective_vp);
    let bottom = rune::memo("bottom-bar", bottom_ver, || {
        build_bottom_bar(s, &pal, effective_vp)
    });

    let vp = crate::state::ViewportProfile::from_size(effective_vp);
    let middle = if let Some(docked) = build_docked_inspector(s, &pal, &kit, effective_vp) {
        if vp.dock_mode == DockMode::Bottom {
            SplitPane::vertical(s.split_ratio_v, main_stage, docked)
                .key("main-split-v")
                .min_first(240.0)
                .min_second(260.0)
                .divider_width(1.0)
                .divider_color(pal.panel_outline)
                .hover_color(pal.accent)
                .active_color(pal.accent)
                .on_change(|st: &mut AppState, r| st.split_ratio_v = r.clamp(0.28, 0.70))
                .on_double_press(|st: &mut AppState| st.split_ratio_v = 0.46)
                .build(&kit)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
        } else {
            SplitPane::horizontal(s.split_ratio_h, main_stage, docked)
                .key("main-split-h")
                .min_first(360.0)
                .min_second(380.0)
                .divider_width(1.0)
                .divider_color(pal.panel_outline)
                .hover_color(pal.accent)
                .active_color(pal.accent)
                .on_change(|st: &mut AppState, r| st.split_ratio_h = r.clamp(0.32, 0.72))
                .on_double_press(|st: &mut AppState| st.split_ratio_h = 0.54)
                .build(&kit)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
        }
    } else {
        main_stage
    };

    let mut root = el()
        .key("runepulse-root")
        .w_full()
        .h_full()
        .fill(pal.bg)
        .focusable(true)
        .on_layout(|st: &mut AppState, r: [f32; 4]| {
            if r[2] > 0.0 && r[3] > 0.0 {
                st.viewport = [r[2], r[3]];
            }
        })
        .on_key_preview(handle_global_key)
        .child(
            col()
                .w_full()
                .h_full()
                .child(hud)
                .child(middle)
                .child(bottom),
        );

    if let Some(overlay) = build_inspector_overlay(s, &pal, &kit, effective_vp) {
        root = root.child(overlay);
    }
    if s.help_open {
        root = root.child(build_help_overlay(s, &pal, effective_vp));
    }

    root
}

fn compute_hud_version(s: &AppState, effective_vp: [f32; 2]) -> u64 {
    let mut h = DefaultHasher::new();
    s.theme.hash(&mut h);
    s.selected_host.hash(&mut h);
    s.view_mode.hash(&mut h);
    s.filter.hash(&mut h);
    s.frozen.hash(&mut h);
    s.help_open.hash(&mut h);
    s.tick_epoch.hash(&mut h);
    (effective_vp[0].round() as i32).hash(&mut h);
    for host in &s.hosts {
        host.status.hash(&mut h);
        host.files.len().hash(&mut h);
        host.active_agent_count().hash(&mut h);
        host.blocked_or_error_count().hash(&mut h);
    }
    h.finish()
}

fn compute_bottom_version(s: &AppState, effective_vp: [f32; 2]) -> u64 {
    let mut h = DefaultHasher::new();
    s.theme.hash(&mut h);
    s.selected_host.hash(&mut h);
    s.filter.hash(&mut h);
    s.spotlight_away.hash(&mut h);
    s.hovered_file.hash(&mut h);
    s.milestones.len().hash(&mut h);
    s.tick_epoch.hash(&mut h);
    (effective_vp[0].round() as i32).hash(&mut h);
    for host in &s.hosts {
        host.files.len().hash(&mut h);
        host.timeline.len().hash(&mut h);
        host.timeline.back().map(|e| e.seq).hash(&mut h);
    }
    h.finish()
}

pub fn app_spec() -> AppSpec<AppState> {
    AppSpec {
        on_key: Some(handle_global_key),
        scenes: SNAPSHOT_SCENES,
        ..AppSpec::new("runepulse", (1360.0, 860.0), AppState::new_live, view)
    }
}

pub fn run_desktop() {
    run_desktop_with_demo(false);
}

pub fn run_desktop_with_demo(demo_mode: bool) {
    let hosts_cfg = load_hosts_config().hosts;
    let init_fn: fn() -> AppState = if demo_mode {
        || {
            let mut st = AppState::new_live();
            st.seed_showcase_fixture();
            st
        }
    } else {
        AppState::new_live
    };
    let spec = AppSpec {
        on_key: Some(handle_global_key),
        scenes: SNAPSHOT_SCENES,
        ..AppSpec::new("runepulse", (1360.0, 860.0), init_fn, view)
    };
    let app = App::new(spec)
        .app_id("runepulse")
        .prewarm_shaders(shaders::all_prewarm_shaders());
    let handle = app.handle();

    if !rune::is_headless() && !demo_mode {
        let cmd_tx = spawn_network_workers(hosts_cfg, handle.clone());
        handle.update(move |st, _| {
            st.cmd_tx = Some(cmd_tx);
        });
        let tick_handle = handle;
        std::thread::Builder::new()
            .name("pulse-cooldown".to_string())
            .spawn(move || {
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    tick_handle.update_if(|st, _| st.tick_cooldown());
                }
            })
            .ok();
    }

    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::file_matched_id;
    use crate::state::{FileInspectorState, InspectorState, SelectedHost, ViewMode};
    use crate::theme::MonokaiVariant;
    use rune::{Env, Key, KeyEvent, Runtime, Tx};

    #[test]
    fn switching_hosts_and_modes_works() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut init = AppState::new_live();
        init.seed_demo_fixture();
        let mut rt = Runtime::new(init, view, (1360.0, 860.0), env);
        rt.frame(0.0);

        let (x, y) = rt.find("host-pill-all").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected_host, SelectedHost::All);

        let (x2, y2) = rt.find("mode-agents").unwrap();
        rt.pointer_down(x2, y2);
        rt.pointer_up(x2, y2);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.view_mode, ViewMode::Agents);
    }

    #[test]
    fn narrow_split_renders_cleanly_without_panic() {
        let env = Env {
            system_dark: false,
            scale: 2.0,
        };
        let mut init = AppState::new_live();
        init.open_demo_diff_inspector();
        init.theme.dark = false;
        let mut rt = Runtime::new(init, view, (860.0, 1080.0), env);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.inspector.is_some());
    }

    #[test]
    fn folder_inspector_diff_preview_does_not_panic() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut init = AppState::new_live();
        init.open_demo_folder_inspector();
        if let Some(InspectorState::Folder(ref mut fo)) = init.inspector {
            let path = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
            let mut fi = FileInspectorState::new(
                "devbox".into(),
                path.clone(),
                file_matched_id("devbox", &path),
                true,
            );
            fi.apply_response(
                pulse_protocol::FileInspectResponse {
                    host: "devbox".into(),
                    path,
                    repo_root: Some("/workspace/data-pipeline".into()),
                    rel_path: Some("src/ingest_worker_v2.py".into()),
                    language: Some("python".into()),
                    diff_base: pulse_protocol::DiffBase::Head,
                    has_preexisting_dirty: false,
                    redacted: false,
                    deleted: false,
                    binary: false,
                    truncated: false,
                    size_bytes: 120,
                    content: Some("print('hi')\n".into()),
                    unified_diff: Some("--- a/x.py\n+++ b/x.py\n@@ -1 +1 @@\n-old\n+new\n".into()),
                    lines_added: 1,
                    lines_removed: 1,
                    touches: Vec::new(),
                },
                true,
            );
            fo.selected_file = Some(fi);
        }
        let mut rt = Runtime::new(init, view, (1360.0, 860.0), env);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt.state.inspector = None;
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn global_on_key_handles_escape_variant_and_guide_without_focus() {
        let mut init = AppState::new_live();
        init.open_demo_diff_inspector();
        init.focused_repo = Some(("devbox".into(), "/workspace/demo".into()));
        init.help_open = true;
        let on_key = app_spec().on_key.expect("AppSpec.on_key must be wired");
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Default::default(),
        };
        let mut tx = Tx::default();
        assert!(on_key(&mut init, &esc, &mut tx));
        assert!(!init.help_open);
        assert!(init.inspector.is_some());

        assert!(on_key(&mut init, &esc, &mut tx));
        assert!(init.inspector.is_none());
        assert!(init.focused_repo.is_some());

        assert!(on_key(&mut init, &esc, &mut tx));
        assert!(init.focused_repo.is_none());

        let v_key = KeyEvent {
            key: Key::Text("v".into()),
            mods: Default::default(),
        };
        let start_var = init.theme.variant;
        assert!(on_key(&mut init, &v_key, &mut tx));
        assert_ne!(init.theme.variant, start_var);
        assert_eq!(init.theme.variant, start_var.next());
        assert_eq!(MonokaiVariant::Spectrum.next(), MonokaiVariant::Standard);
    }

    #[test]
    fn copy_nudge_falls_back_when_file_not_in_live_nodes_and_expires() {
        let (tx_cmd, rx_cmd) = std::sync::mpsc::channel();
        let mut init = AppState::new_live();
        init.cmd_tx = Some(tx_cmd);
        let path = "/workspace/demo/src/big.rs".to_string();
        let mut fi = FileInspectorState::new(
            "local".into(),
            path.clone(),
            file_matched_id("local", &path),
            true,
        );
        fi.apply_response(
            pulse_protocol::FileInspectResponse {
                host: "local".into(),
                path,
                repo_root: Some("/workspace/demo".into()),
                rel_path: Some("src/big.rs".into()),
                language: Some("rust".into()),
                diff_base: pulse_protocol::DiffBase::Head,
                has_preexisting_dirty: false,
                redacted: false,
                deleted: false,
                binary: false,
                truncated: false,
                size_bytes: 5000,
                content: Some("fn x() {}\n".repeat(450)),
                unified_diff: None,
                lines_added: 12,
                lines_removed: 3,
                touches: Vec::new(),
            },
            true,
        );
        init.inspector = Some(InspectorState::File(Box::new(fi)));

        let mut tx = Tx::default();
        assert!(init.copy_active_nudge(&mut tx));
        assert!(init.nudge_copied_ms.is_some());
        let cmd = rx_cmd.try_recv().expect("should enqueue CopyClipboard");
        match cmd {
            crate::hosts::WorkerCmd::CopyClipboard(prompt) => {
                assert!(prompt.contains("src/big.rs"));
                assert!(prompt.contains("450L"));
            }
            other => panic!("unexpected cmd: {other:?}"),
        }

        // Simulate >2.5s elapsed and verify tick_cooldown resets the copied badge even while frozen.
        init.frozen = true;
        init.nudge_copied_ms = Some(init.nudge_copied_ms.unwrap().saturating_sub(3_000));
        assert!(init.tick_cooldown());
        assert!(init.nudge_copied_ms.is_none());
    }

    #[test]
    fn semantic_zoom_unmasks_hidden_labels_and_keeps_plates_crisp() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut init = AppState::new_live();
        init.seed_burst_fixture();
        let mut rt = Runtime::new(init, view, (1360.0, 860.0), env);
        rt.frame(0.0);

        let plates_before = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("plate-")))
            .count();

        let mut tx = Tx::default();
        rt.state.active_camera_mut().zoom_by(1.9, &mut tx);
        rt.frame(1.0 / 60.0);

        let plates_after = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("plate-")))
            .count();
        assert!(
            plates_after > plates_before,
            "semantic zoom should reveal hidden burst labels (before={plates_before}, after={plates_after})"
        );
    }

    #[test]
    fn stream_reconciles_healed_milestones_preserves_output_tail_and_scrubs_pruned_clones() {
        use pulse_protocol::{
            AgentInfo, AgentStatus, CloneLink, FileNode, FileSignals, PulseAction, RepoInfo,
            StreamEvent, TimelineEvent,
        };

        let mut st = AppState::new_live();
        st.seed_demo_fixture();
        let hid = st.hosts[0].config.id.clone();
        st.hosts[0].files.clear();
        st.hosts[0].agents.clear();
        st.milestones.clear();

        // 1. AgentUpdate output_tail preserve-on-None + no-op skip + explicit clear
        let base_agent = AgentInfo {
            id: "ag-1".into(),
            terminal_id: None,
            pane_id: None,
            session_id: None,
            harness: "pi".into(),
            label: "ag-1".into(),
            workspace: None,
            repo_root: None,
            status: AgentStatus::Done,
            blocked_reason: None,
            active_tool: None,
            active_path: None,
            active_since_ms: None,
            last_exit_code: Some(0),
            output_tail: Some("vitest: 42 passed".into()),
            subagents: Vec::new(),
            updated_at_ms: 1000,
            fg_pid: None,
            bash_error_streak: 0,
            mutated_folders: 0,
            drifted_repo: None,
        };
        assert!(st.apply_stream_event(
            &hid,
            StreamEvent::AgentUpdate {
                seq: 1,
                agent: base_agent.clone(),
            },
        ));
        let mut omitted = base_agent.clone();
        omitted.output_tail = None;
        omitted.updated_at_ms = 2000;
        assert!(
            !st.apply_stream_event(
                &hid,
                StreamEvent::AgentUpdate {
                    seq: 2,
                    agent: omitted
                }
            ),
            "semantic no-op AgentUpdate should not trigger UI redraw"
        );
        assert_eq!(
            st.hosts[0].agents[0].output_tail.as_deref(),
            Some("vitest: 42 passed")
        );
        let mut cleared = base_agent;
        cleared.output_tail = Some(String::new());
        cleared.status = AgentStatus::Working;
        assert!(st.apply_stream_event(
            &hid,
            StreamEvent::AgentUpdate {
                seq: 3,
                agent: cleared,
            },
        ));
        assert_eq!(st.hosts[0].agents[0].output_tail, None);

        // 2. Transient GUT milestone heals cleanly when GitStats zeroes gutted_pct
        let mut gutted = FileNode {
            path: "/repo/a.ts".into(),
            repo_root: "/repo".into(),
            rel_path: "a.ts".into(),
            folder: "".into(),
            filename: "a.ts".into(),
            last_action: PulseAction::Edit,
            last_agent_id: None,
            last_agent_label: None,
            touching_agents: Vec::new(),
            git_status: Some("M".into()),
            lines_added: 10,
            lines_removed: 900,
            redacted: false,
            deleted: false,
            first_seen_ms: 1000,
            last_touched_ms: 1000,
            last_mutated_ms: Some(1000),
            touch_count: 1,
            last_line: None,
            line_count: Some(20),
            baseline_line_count: Some(920),
            recent_mutations_3m: 1,
            thrash_score: 0,
            active_mutators: Vec::new(),
            clones: vec![CloneLink {
                peer_path: "/repo/b.ts".into(),
                shared_lines: 20,
                line_start: 1,
                peer_line_start: 1,
                is_stem_twin: false,
            }],
            signals: FileSignals {
                gutted_pct: 98,
                ..Default::default()
            },
        };
        let ev = TimelineEvent {
            seq: 4,
            ts_ms: 1000,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            action: PulseAction::Edit,
            path: Some("/repo/a.ts".into()),
            repo_root: Some("/repo".into()),
            line_start: None,
            line_end: None,
            exit_code: None,
            summary: "edit".into(),
        };
        st.apply_stream_event(
            &hid,
            StreamEvent::FilePulse {
                seq: 4,
                file: gutted.clone(),
                event: ev,
            },
        );
        assert!(
            st.milestones
                .iter()
                .any(|m| m.kind == crate::state::MilestoneKind::CodeGutted)
        );
        gutted.signals.gutted_pct = 0;
        st.apply_stream_event(
            &hid,
            StreamEvent::GitStats {
                seq: 5,
                repo: RepoInfo {
                    root: "/repo".into(),
                    name: "repo".into(),
                    branch: Some("main".into()),
                    dirty_files: 1,
                    last_activity_ms: 1500,
                },
                files: vec![gutted],
            },
        );
        assert!(
            !st.milestones
                .iter()
                .any(|m| m.kind == crate::state::MilestoneKind::CodeGutted),
            "healed CodeGutted milestone must be pruned"
        );

        // 3. FilesPruned scrubs dangling CloneLinks pointing at pruned peer
        st.apply_stream_event(
            &hid,
            StreamEvent::FilesPruned {
                seq: 6,
                paths: vec!["/repo/b.ts".into()],
            },
        );
        assert!(st.hosts[0].files[0].clones.is_empty());

        // 4. Test & doc files do not trigger ThresholdCrossed
        let mut test_f = st.hosts[0].files[0].clone();
        test_f.rel_path = "tests/big.test.ts".into();
        test_f.filename = "big.test.ts".into();
        test_f.baseline_line_count = Some(300);
        test_f.line_count = Some(500);
        assert_eq!(crate::orbit::metrics::crossed_threshold(&test_f), None);
    }
}
