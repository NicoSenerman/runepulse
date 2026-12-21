use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::tok::motion;
use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::zoom_pan::CanvasBounds;
use rune_kit::{Canvas, WheelMode};

use crate::format::{
    build_display_names_capped, file_matched_id, format_compact_age, format_lines_compact,
    middle_truncate,
};
use crate::orbit::layout::{LabelTier, RepoPackInput, layout_orbital_stage};
use crate::orbit::metrics::{BLOAT_WARN_LINES, action_heat_rgb, compute_heat, is_contested};
use crate::orbit::nodes::{
    build_equatorial_nameplate, build_file_orb_node, build_orbit_agent_beacon,
    build_plate_leader_tick,
};
use crate::orbit::well::{add_repo_well_layer, build_agent_tether, build_clone_chord};
use crate::shaders::CurveMode;
use crate::state::selectors::{partition_host_repos, resolve_tether_target};
use crate::state::{AppState, HostRuntime, SelectedHost, StageFilter};
use crate::theme::{TYPE_HUD, TYPE_MICRO, TYPE_MONO, TYPE_REPO};
use crate::views::agent_chip::build_agent_chip;
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

pub fn build_orbital_constellation(
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    visible_files: &[&FileNode],
) -> El {
    let pal = ctx.pal;
    let max_name_chars = if ctx.stage_w < 680.0 {
        22
    } else if ctx.stage_w < 1040.0 {
        28
    } else {
        34
    };
    let display_names = build_display_names_capped(visible_files, false, max_name_chars);
    let focused_root = ctx
        .s
        .focused_repo
        .as_ref()
        .filter(|(hid, _)| hid == &h.config.id)
        .map(|(_, r)| r.as_str());

    let (primary_repos, mut quiet_read_files) =
        partition_host_repos(h, visible_files, focused_root);

    if primary_repos.is_empty() {
        return el().w_full().h(ctx.stage_h.max(320.0)).center().child(
            col()
                .items_center()
                .gap(10.0)
                .child(
                    text("No files match the current filter")
                        .font(TYPE_REPO)
                        .color(pal.muted),
                )
                .child(
                    row()
                        .px(10.0)
                        .py(5.0)
                        .radius(pal.radii.control)
                        .fill(pal.surface)
                        .border(1.0, pal.border)
                        .hover_fill(pal.surface_alt)
                        .on_press(|st: &mut AppState| {
                            st.focused_repo = None;
                            st.filter = StageFilter::All;
                        })
                        .child(text("Reset View").font(TYPE_HUD).color(pal.fg_dim)),
                ),
        );
    }

    let file_by_path: HashMap<&str, &FileNode> = visible_files
        .iter()
        .map(|f| (f.path.as_str(), *f))
        .collect();
    let agent_by_id: HashMap<&str, &AgentInfo> =
        h.agents.iter().map(|a| (a.id.as_str(), a)).collect();

    let attached_agent_ids: Vec<&str> = primary_repos
        .iter()
        .flat_map(|r| r.agents.iter().map(|a| a.id.as_str()))
        .collect();
    let unattached_agents: Vec<&AgentInfo> = h
        .agents
        .iter()
        .filter(|a| {
            focused_root.is_none()
                && !attached_agent_ids.contains(&a.id.as_str())
                && matches!(a.status, AgentStatus::Working | AgentStatus::Blocked)
        })
        .collect();

    let top_chrome_h = if focused_root.is_some() || !unattached_agents.is_empty() {
        44.0
    } else {
        0.0
    };
    let bottom_dock_h = if quiet_read_files.is_empty() {
        0.0
    } else {
        48.0
    };
    let canvas_avail_h = (ctx.stage_h - top_chrome_h - bottom_dock_h).max(340.0);

    let pack_inputs: Vec<RepoPackInput<'_>> = primary_repos
        .iter()
        .map(|b| {
            let repo_name = b
                .repo_info
                .map(|r| r.name.as_str())
                .unwrap_or_else(|| b.root.rsplit('/').next().unwrap_or(b.root));
            let branch = b.repo_info.and_then(|r| r.branch.as_deref());
            let bloated_count = b
                .mutations
                .iter()
                .chain(b.reads.iter())
                .filter(|f| f.line_count.is_some_and(|n| n >= BLOAT_WARN_LINES))
                .count();
            RepoPackInput {
                root: b.root,
                repo_name,
                branch,
                bloated_count,
                mutations: &b.mutations,
                reads: &b.reads,
                agents: b
                    .agents
                    .iter()
                    .take(3)
                    .map(|a| (a.id.clone(), estimate_beacon_width(a)))
                    .collect(),
            }
        })
        .collect();

    let (mut placed_wells, canvas_h) = cached_orbital_layout(
        &h.config.id,
        &pack_inputs,
        &display_names,
        ctx.stage_w,
        canvas_avail_h,
        focused_root,
        ctx.now,
    );

    // Apply per-repo user drag offsets cleanly as a rigid body so cores + nodes move together.
    for well in &mut placed_wells {
        if let Some(&[dx, dy]) = ctx
            .s
            .repo_offsets
            .get(&(h.config.id.clone(), well.root.clone()))
            && (dx.abs() > 0.01 || dy.abs() > 0.01)
        {
            well.cx += dx;
            well.cy += dy;
            well.crest_x += dx;
            well.crest_y += dy;
            for orb in &mut well.orbs {
                orb.cx += dx;
                orb.cy += dy;
                orb.label_x += dx;
                orb.label_y += dy;
            }
            for beacon in &mut well.beacons {
                beacon.x += dx;
                beacon.y += dy;
            }
            for sec in &mut well.sectors {
                sec.x += dx;
                sec.y += dy;
            }
        }
    }

    let host_id = h.config.id.clone();
    let mut canvas = el()
        .key(format!("orbital-canvas-{host_id}"))
        .w(ctx.stage_w)
        .h(canvas_h);

    // Layer 1: Repo Gravity Wells + Floating Crests
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        canvas = add_repo_well_layer(canvas, ctx, h, well, bucket, focused_root.is_some());
    }

    // Layer 2a: Harmonic Violet Clone Chords between twin / duplicated files inside each well
    let mut drawn_clones: HashSet<(&str, &str)> = HashSet::new();
    for well in &placed_wells {
        let orb_by_path: HashMap<&str, &crate::orbit::layout::PlacedOrb> =
            well.orbs.iter().map(|o| (o.path.as_str(), o)).collect();
        for orb in &well.orbs {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            for link in &file.clones {
                let Some(peer_orb) = orb_by_path.get(link.peer_path.as_str()) else {
                    continue;
                };
                let key = if orb.path <= peer_orb.path {
                    (orb.path.as_str(), peer_orb.path.as_str())
                } else {
                    (peer_orb.path.as_str(), orb.path.as_str())
                };
                if !drawn_clones.insert(key) {
                    continue;
                }
                let hovered_pair = ctx.s.hovered_file.as_ref().is_some_and(|(hid, p)| {
                    hid == &host_id && (p == &orb.path || p == &peer_orb.path)
                });
                let intensity = if hovered_pair {
                    1.0
                } else if ctx.s.spotlight_away {
                    0.85
                } else {
                    0.56
                };
                canvas = canvas.child(build_clone_chord(
                    &host_id,
                    orb,
                    peer_orb,
                    well,
                    pal.purple_rgb,
                    intensity,
                ));
            }
        }
    }

    // Layer 2b: Live Agent -> File Energy Tethers (with thrash stutter + converging contention beams)
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        for beacon in &well.beacons {
            let Some(agent) = agent_by_id.get(beacon.agent_id.as_str()) else {
                continue;
            };
            let mut targets = Vec::new();
            if let Some(primary) = resolve_tether_target(agent, well, bucket, &file_by_path) {
                targets.push(primary);
            }
            // Also draw converging tether onto any contested file this agent is actively mutating
            for orb in &well.orbs {
                if targets.iter().any(|t| t.path == orb.path) {
                    continue;
                }
                if let Some(f) = file_by_path.get(orb.path.as_str())
                    && is_contested(f)
                    && f.active_mutators.iter().any(|a| a == &agent.id)
                {
                    targets.push(orb);
                }
            }

            for target in targets {
                let is_active_target = agent.active_path.as_deref() == Some(target.path.as_str());
                let ag_hovered = ctx
                    .s
                    .hovered_agent
                    .as_ref()
                    .is_some_and(|(hid, aid)| hid == &host_id && aid == &agent.id);
                let file_hovered = ctx
                    .s
                    .hovered_file
                    .as_ref()
                    .is_some_and(|(hid, p)| hid == &host_id && p == &target.path);
                let dimmed = ctx
                    .s
                    .hovered_agent
                    .as_ref()
                    .is_some_and(|(hid, aid)| !(hid == &host_id && aid == &agent.id));
                let target_file = file_by_path.get(target.path.as_str()).copied();
                let is_thrash = target_file.is_some_and(|f| f.thrash_score >= 50)
                    || agent.bash_error_streak >= 2;
                let tether_rgb = if agent.status == AgentStatus::Blocked {
                    pal.yellow_rgb
                } else if is_thrash {
                    pal.coral_rgb
                } else if let Some(f) = target_file {
                    let hm = compute_heat(f, ctx.now);
                    action_heat_rgb(f, hm.heat.max(0.65), pal)
                } else {
                    pal.amber_rgb
                };
                let intensity = if dimmed {
                    0.12
                } else if ag_hovered || file_hovered || is_thrash {
                    1.0
                } else if is_active_target {
                    0.88
                } else {
                    0.46
                };
                let target_is_fresh =
                    target_file.is_some_and(|f| compute_heat(f, ctx.now).freshness > 0.01);
                canvas = canvas.child(build_agent_tether(
                    &host_id,
                    &agent.id,
                    beacon,
                    target,
                    well,
                    tether_rgb,
                    intensity,
                    ctx.animate_gpu
                        && (target_is_fresh || ag_hovered || (is_active_target && is_thrash)),
                    if is_thrash {
                        CurveMode::ThrashTether
                    } else {
                        CurveMode::Tether
                    },
                ));
            }
        }
    }

    // Layer 3: Mass-Scaled Volumetric File Orbs + Displaced Nameplate Leader Ticks
    for well in &placed_wells {
        for orb in &well.orbs {
            if let Some(file) = file_by_path.get(orb.path.as_str()) {
                canvas = canvas.child(build_file_orb_node(ctx, &host_id, file, orb));
                if let Some(tick) = build_plate_leader_tick(ctx, &host_id, file, orb) {
                    canvas = canvas.child(tick);
                }
            }
        }
    }

    // Layer 4a: Persistent Equatorial HUD Transponder Nameplates (collision-free)
    let mut promoted_plates = Vec::new();
    for well in &placed_wells {
        for orb in &well.orbs {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            let hovered = ctx
                .s
                .hovered_file
                .as_ref()
                .is_some_and(|(hid, p)| hid == &host_id && p == &file.path);
            let inspected_docked = ctx.is_docked
                && ctx.inspected_id == Some(file_matched_id(&host_id, &file.path).as_str());
            if hovered || inspected_docked {
                promoted_plates.push((file, orb));
                continue;
            }
            if orb.label_tier == LabelTier::HoverOnly {
                continue;
            }
            let label = display_names
                .get(&file.path)
                .map(String::as_str)
                .unwrap_or(&file.filename);
            canvas = canvas.child(build_equatorial_nameplate(
                ctx, &host_id, file, orb, label, false,
            ));
        }
    }

    // Layer 5: Orbiting Agent Beacons
    for well in &placed_wells {
        for beacon in &well.beacons {
            if let Some(agent) = agent_by_id.get(beacon.agent_id.as_str()) {
                canvas = canvas.child(build_orbit_agent_beacon(ctx, h, agent, beacon));
            }
        }
    }

    // Layer 6: Promoted Hovered / Docked-Inspected Nameplate on top of everything
    for (file, orb) in promoted_plates {
        let label = display_names
            .get(&file.path)
            .map(String::as_str)
            .unwrap_or(&file.filename);
        canvas = canvas.child(build_equatorial_nameplate(
            ctx, &host_id, file, orb, label, true,
        ));
    }

    let mut page = col()
        .key(format!("stage-page-{host_id}"))
        .w_full()
        .h_full()
        .mount_whole();
    if focused_root.is_some() || !unattached_agents.is_empty() {
        let mut strip = row()
            .key(format!("stage-strip-{host_id}"))
            .w_full()
            .items_center()
            .gap(10.0)
            .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
            .pt(10.0)
            .flex_wrap();
        if let Some(fr) = focused_root {
            let rname = fr.rsplit('/').next().unwrap_or(fr);
            strip = strip
                .child(
                    row()
                        .key("focused-repo-bar")
                        .px(10.0)
                        .py(5.0)
                        .radius(pal.radii.control)
                        .fill(pal.surface)
                        .border(1.0, pal.border)
                        .hover_fill(pal.surface_alt)
                        .press_scale(0.97)
                        .motion(motion::SNAP)
                        .on_press(|st: &mut AppState| st.focused_repo = None)
                        .child(text("← All orbits (Esc)").font(TYPE_HUD).color(pal.fg_dim)),
                )
                .child(
                    text(format!("FOCUSED · {rname}"))
                        .font(TYPE_MICRO)
                        .color(pal.accent),
                );
        }
        for a in unattached_agents.into_iter().take(6) {
            strip = strip.child(build_agent_chip(ctx.s, h, a, pal, true));
        }
        page = page.child(strip);
    }

    // Always mount rune_kit::Canvas on single-host Orbital view (portrait, laptop, wide, docked,
    // and tall multi-repo stacks): plain wheel zooms around cursor, drag empty space pans,
    // double-click / `0` resets zoom & custom repo offsets.
    let stage_body = if !ctx.in_all_zone {
        let zoom_ref = match ctx.s.selected_host {
            SelectedHost::One(idx) => ctx
                .s
                .hosts
                .get(idx)
                .map(|hr| &hr.zoom)
                .unwrap_or(&ctx.s.all_zoom),
            SelectedHost::All => &ctx.s.all_zoom,
        };
        let scale_pct = (zoom_ref.scale() * 100.0).round() as i32;
        let has_offsets = ctx.s.repo_offsets.keys().any(|(hid, _)| hid == &host_id);
        let zoom_canvas = Canvas::new(
            |st: &mut AppState| st.active_zoom_mut(),
            [ctx.stage_w, canvas_h],
            canvas,
        )
        .key(format!("zoom-canvas-{host_id}"))
        .bounds(CanvasBounds::Unbounded)
        .wheel_mode(WheelMode::Zoom)
        .min_scale(0.35)
        .max_scale(3.5)
        .build(zoom_ref, [ctx.stage_w, canvas_avail_h])
        .w(ctx.stage_w)
        .h(canvas_avail_h);

        let zoom_hud = build_zoom_controls(pal, scale_pct, !zoom_ref.fitted() || has_offsets);
        el().key(format!("zoom-stage-wrap-{host_id}"))
            .w(ctx.stage_w)
            .h(canvas_avail_h)
            .clip_soft(0.0)
            .child(zoom_canvas)
            .child(
                el().key(format!("zoom-hud-pos-{host_id}"))
                    .absolute(
                        (ctx.stage_w - 178.0).max(8.0),
                        (canvas_avail_h - 38.0).max(8.0),
                    )
                    .paint_order(40)
                    .child(zoom_hud),
            )
    } else {
        canvas
    };

    page = page.child(stage_body);

    if !quiet_read_files.is_empty() {
        quiet_read_files.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.filename.cmp(&b.1.filename)));
        let mut qrow = row()
            .key(format!("quiet-reads-{}", h.config.id))
            .w_full()
            .items_center()
            .gap(10.0)
            .flex_wrap()
            .px(14.0)
            .py(8.0)
            .radius(pal.radii.panel)
            .fill(pal.tint(pal.surface, if pal.dark { 0.72 } else { 0.86 }))
            .border(1.0, pal.panel_outline)
            .child(text("QUIET READS").font(TYPE_MICRO).color(pal.muted));
        let total_qr = quiet_read_files.len();
        for (rname, f) in quiet_read_files.into_iter().take(12) {
            let hid = h.config.id.clone();
            let path = f.path.clone();
            let mid = file_matched_id(&hid, &path);
            let age = format_compact_age(f.last_touched_ms, ctx.now);
            let lines = f
                .line_count
                .filter(|&n| n > 0)
                .map(|n| format!(" {}", format_lines_compact(n)))
                .unwrap_or_default();
            qrow = qrow.child(
                row()
                    .key(format!("qr-{hid}-{path}"))
                    .items_center()
                    .gap(6.0)
                    .px(8.0)
                    .py(3.0)
                    .radius(pal.radii.control)
                    .fill(Color::TRANSPARENT)
                    .hover_fill(pal.tint(pal.read_cyan, 0.12))
                    .press_scale(0.98)
                    .motion(motion::SNAP)
                    .on_press(move |st: &mut AppState, tx: &mut Tx| {
                        st.open_file_inspector(hid.clone(), path.clone(), mid.clone(), tx);
                    })
                    .child(status_dot(5.0, pal.tint(pal.read_cyan, 0.76)))
                    .child(
                        text(middle_truncate(rname, 16))
                            .font(TYPE_MONO)
                            .color(pal.muted),
                    )
                    .child(
                        text(middle_truncate(&f.filename, 28))
                            .font(TYPE_MONO)
                            .color(pal.fg_dim),
                    )
                    .child(
                        text(format!("{lines} · {age}"))
                            .font(TYPE_MONO)
                            .color(pal.muted),
                    ),
            );
        }
        if total_qr > 12 {
            qrow = qrow.child(
                text(format!("+{} more", total_qr - 12))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
        }
        page = page.child(
            col()
                .key(format!("qr-wrap-{host_id}"))
                .w_full()
                .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
                .pb(10.0)
                .child(qrow),
        );
    }

    page
}

fn cached_orbital_layout(
    host_id: &str,
    pack_inputs: &[RepoPackInput<'_>],
    display_names: &HashMap<String, String>,
    stage_w: f32,
    canvas_avail_h: f32,
    focused_root: Option<&str>,
    now_ms: u64,
) -> (Vec<crate::orbit::layout::PlacedRepoWell>, f32) {
    let mut hasher = DefaultHasher::new();
    host_id.hash(&mut hasher);
    (stage_w.round() as i32).hash(&mut hasher);
    (canvas_avail_h.round() as i32).hash(&mut hasher);
    focused_root.hash(&mut hasher);
    pack_inputs.len().hash(&mut hasher);
    for r in pack_inputs {
        r.root.hash(&mut hasher);
        r.repo_name.hash(&mut hasher);
        r.branch.hash(&mut hasher);
        r.bloated_count.hash(&mut hasher);
        r.agents.len().hash(&mut hasher);
        for (aid, aw) in &r.agents {
            aid.hash(&mut hasher);
            (aw.round() as i32).hash(&mut hasher);
        }
        r.mutations.len().hash(&mut hasher);
        r.reads.len().hash(&mut hasher);
        for f in r.mutations.iter().chain(r.reads.iter()) {
            f.path.hash(&mut hasher);
            (f.last_action as u8).hash(&mut hasher);
            f.deleted.hash(&mut hasher);
            f.redacted.hash(&mut hasher);
            f.line_count.hash(&mut hasher);
            f.baseline_line_count.hash(&mut hasher);
            f.lines_added.hash(&mut hasher);
            f.lines_removed.hash(&mut hasher);
            f.touch_count.hash(&mut hasher);
            (f.thrash_score >= 50).hash(&mut hasher);
            f.active_mutators.len().hash(&mut hasher);
            f.clones.len().hash(&mut hasher);
            f.signals.oscillating.hash(&mut hasher);
            (f.signals.gutted_pct > 0).hash(&mut hasher);
            (f.signals.stub_count > 0).hash(&mut hasher);
            (f.signals.test_skips_added > 0 || f.signals.test_assertions_dropped > 0)
                .hash(&mut hasher);
            (f.signals.escape_delta > 0).hash(&mut hasher);
            f.signals.secret_leak_line.is_some().hash(&mut hasher);
            display_names.get(&f.path).hash(&mut hasher);
            // Coarse heat bucket prevents unnecessary O(N^2) repacking on every 1Hz cooldown tick
            let age_s = now_ms.saturating_sub(f.last_touched_ms) / 1000;
            let bucket: u8 = if age_s < 20 {
                0
            } else if age_s < 90 {
                1
            } else if age_s < 300 {
                2
            } else {
                3
            };
            bucket.hash(&mut hasher);
        }
    }
    let key = hasher.finish();

    type LayoutCacheEntry = (u64, Vec<crate::orbit::layout::PlacedRepoWell>, f32);
    thread_local! {
        static CACHE: RefCell<HashMap<String, LayoutCacheEntry>> =
            RefCell::new(HashMap::new());
    }
    CACHE.with(|cell| {
        if let Some((cached_key, wells, ch)) = cell.borrow().get(host_id)
            && *cached_key == key
        {
            return (wells.clone(), *ch);
        }
        let (wells, ch) = layout_orbital_stage(
            pack_inputs,
            display_names,
            stage_w,
            canvas_avail_h,
            focused_root.is_some(),
            now_ms,
        );
        let mut map = cell.borrow_mut();
        if map.len() > 8 {
            map.clear();
        }
        map.insert(host_id.to_string(), (key, wells.clone(), ch));
        (wells, ch)
    })
}

fn build_zoom_controls(pal: &crate::theme::Palette, scale_pct: i32, dirty: bool) -> El {
    let mut bar = row()
        .key("zoom-controls")
        .items_center()
        .gap(4.0)
        .px(6.0)
        .py(3.0)
        .radius(pal.radii.pill)
        .fill(pal.tint(pal.bg, if pal.dark { 0.88 } else { 0.94 }))
        .border(1.0, pal.panel_outline)
        .child(
            row()
                .key("zoom-out-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(0.8, tx))
                .child(text("−").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            text(format!("{scale_pct}%"))
                .font(TYPE_MONO)
                .color(if dirty { pal.accent } else { pal.muted }),
        )
        .child(
            row()
                .key("zoom-in-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(1.25, tx))
                .child(text("+").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            row()
                .key("zoom-fit-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.reset_active_zoom(tx))
                .child(
                    text("Fit")
                        .font(TYPE_MONO)
                        .color(if dirty { pal.fg } else { pal.muted }),
                ),
        );
    if pal.radii.pill > 0.0 {
        bar = bar.continuous_corners();
    }
    bar
}

fn estimate_beacon_width(a: &AgentInfo) -> f32 {
    let label_chars = a.label.chars().count().min(20);
    let sub_chars = if a.subagents.is_empty() { 0 } else { 4 };
    let extra_chars = if a.status == AgentStatus::Blocked {
        8
    } else if a.bash_error_streak > 0 {
        5
    } else if a.drifted_repo.is_some() {
        11
    } else if a.mutated_folders >= 4 {
        9
    } else {
        0
    };
    ((label_chars + sub_chars + extra_chars) as f32 * 7.6 + 44.0).clamp(132.0, 260.0)
}
