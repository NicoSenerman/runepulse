use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, MagnifyEvent, Tx, WheelEvent, col, el, row, text};

use crate::format::{
    build_display_names_capped, file_matched_id, format_compact_age, format_lines_compact,
    middle_truncate,
};
use crate::orbit::labels::{estimate_nameplate_size, place_global_labels_for_zoom};
use crate::orbit::layout::{LabelTier, PlacedRepoWell, RepoPackInput, layout_orbital_stage};
use crate::orbit::metrics::{
    action_heat_rgb, compute_heat, is_bloated_alarm, is_contested, is_generated_or_lockfile,
};
use crate::orbit::nodes::{
    build_equatorial_nameplate, build_file_orb_node, build_orbit_agent_beacon,
    build_plate_leader_tick,
};
use crate::orbit::well::{
    WellDragFeel, add_repo_well_layer, build_agent_tether, build_clone_chord,
    build_clone_midpoint_pill,
};
use crate::shaders::CurveMode;
use crate::state::selectors::{partition_host_repos, resolve_tether_target};
use crate::state::{AppState, HostRuntime, StageFilter};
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
                .filter(|f| is_bloated_alarm(f))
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

    let host_id = h.config.id.clone();
    let has_offsets =
        focused_root.is_none() && ctx.s.repo_offsets.keys().any(|(hid, _)| hid == &host_id);
    let cam = &h.camera;
    if !ctx.in_all_zone {
        cam.set_viewport([ctx.stage_w, canvas_avail_h]);
        cam.set_content_height(canvas_h);
    }
    let zoom_scale = if ctx.in_all_zone { 1.0 } else { cam.scale() };
    let camera_active = !ctx.in_all_zone && !cam.is_default();

    // Apply per-repo user drag offsets in world space so cores + nodes move as a rigid body.
    // Ignore manual offsets when focused on a single repo so the focused stage stays centered.
    if focused_root.is_none() {
        for well in &mut placed_wells {
            if let Some(&[dx, dy]) = ctx
                .s
                .repo_offsets
                .get(&(host_id.clone(), well.root.clone()))
                && (dx.abs() > 0.01 || dy.abs() > 0.01)
            {
                offset_well(well, dx, dy);
            }
        }
    }

    // Semantic zoom projection: spread world positions & membranes by `scale`, grow orbs
    // sub-linearly so dense clusters physically bloom open, relax filename truncation, and
    // re-solve collision-proof nameplates in crisp 1x screen space so hidden labels appear!
    let active_display_names = if !ctx.in_all_zone && (zoom_scale >= 1.22 || zoom_scale <= 0.78) {
        let zoomed_chars = if zoom_scale >= 1.75 {
            58
        } else if zoom_scale >= 1.22 {
            44
        } else {
            (max_name_chars * 3 / 4).max(16)
        };
        Some(build_display_names_capped(
            visible_files,
            false,
            zoomed_chars,
        ))
    } else {
        None
    };
    let render_names = active_display_names.as_ref().unwrap_or(&display_names);

    if camera_active {
        project_wells_for_camera(
            &mut placed_wells,
            cam,
            &file_by_path,
            render_names,
            ctx.stage_w,
            canvas_avail_h,
            focused_root.is_some(),
        );
    }

    let view_h = if ctx.in_all_zone {
        canvas_h
    } else {
        canvas_avail_h
    };
    let cull_pad = 160.0;
    let in_view_pt = |x: f32, y: f32, pad: f32| -> bool {
        if ctx.in_all_zone {
            return true;
        }
        x >= -pad && x <= ctx.stage_w + pad && y >= -pad && y <= view_h + pad
    };

    let allow_well_drag = !ctx.in_all_zone && zoom_scale <= 1.05;

    let mut canvas = el()
        .key(format!("orbital-canvas-{host_id}"))
        .w(ctx.stage_w)
        .h(view_h);

    // Layer 1: Repo Gravity Wells + Floating Crests
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        if !in_view_pt(well.cx, well.cy, well.radius + 80.0) {
            continue;
        }
        canvas = add_repo_well_layer(
            canvas,
            ctx,
            h,
            well,
            bucket,
            focused_root.is_some(),
            allow_well_drag,
        );
    }

    // Layer 2a: Harmonic Violet Clone Chords between twin / duplicated files inside each well
    let mut drawn_clones: HashSet<(&str, &str)> = HashSet::new();
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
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
                if !in_view_pt(orb.cx, orb.cy, cull_pad)
                    && !in_view_pt(peer_orb.cx, peer_orb.cy, cull_pad)
                {
                    continue;
                }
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
                } else if ctx.s.spotlight_away || zoom_scale >= 1.25 {
                    0.85
                } else {
                    0.58
                };
                canvas = canvas.child(build_clone_chord(
                    &host_id,
                    orb,
                    peer_orb,
                    well,
                    pal.purple_rgb,
                    intensity,
                    feel.tether_spring,
                    feel.z_lift,
                ));
                if zoom_scale >= 1.30 {
                    canvas = canvas.child(build_clone_midpoint_pill(
                        &host_id,
                        orb,
                        peer_orb,
                        well,
                        link.shared_lines,
                        link.is_stem_twin,
                        feel.tether_spring,
                        feel.z_lift,
                        pal,
                    ));
                }
            }
        }
    }

    // Layer 2b: Live Agent -> File Energy Tethers (with thrash stutter + converging contention beams)
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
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
                if !in_view_pt(beacon.x, beacon.y, cull_pad)
                    && !in_view_pt(target.cx, target.cy, cull_pad)
                {
                    continue;
                }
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
                let base_intensity = if dimmed {
                    0.12
                } else if ag_hovered || file_hovered || is_thrash {
                    1.0
                } else if is_active_target {
                    0.88
                } else {
                    0.46
                };
                let intensity = if feel.grabbed {
                    base_intensity * 0.78
                } else {
                    base_intensity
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
                    feel.tether_spring,
                    feel.z_lift,
                ));
            }
        }
    }

    // Layer 3: Mass-Scaled Volumetric File Orbs + Displaced Nameplate Leader Ticks
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for orb in &well.orbs {
            if !in_view_pt(orb.cx, orb.cy, orb.r + 48.0) {
                continue;
            }
            if let Some(file) = file_by_path.get(orb.path.as_str()) {
                let orb_spring =
                    feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
                canvas = canvas.child(build_file_orb_node(
                    ctx,
                    &host_id,
                    file,
                    orb,
                    orb_spring,
                    feel.z_lift,
                ));
                if let Some(tick) =
                    build_plate_leader_tick(ctx, &host_id, file, orb, orb_spring, feel.z_lift)
                {
                    canvas = canvas.child(tick);
                }
            }
        }
    }

    // Layer 4a: Persistent Equatorial HUD Transponder Nameplates (collision-free)
    let mut promoted_plates = Vec::new();
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for orb in &well.orbs {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            let orb_spring =
                feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
            let hovered = ctx
                .s
                .hovered_file
                .as_ref()
                .is_some_and(|(hid, p)| hid == &host_id && p == &file.path);
            let inspected_docked = ctx.is_docked
                && ctx.inspected_id == Some(file_matched_id(&host_id, &file.path).as_str());
            if hovered || inspected_docked {
                if in_view_pt(orb.cx, orb.cy, 220.0) {
                    promoted_plates.push((file, orb, orb_spring, feel.z_lift));
                }
                continue;
            }
            if orb.label_tier == LabelTier::HoverOnly
                || !in_view_pt(orb.label_x, orb.label_y, 200.0)
            {
                continue;
            }
            let label = render_names
                .get(&file.path)
                .map(String::as_str)
                .unwrap_or(&file.filename);
            canvas = canvas.child(build_equatorial_nameplate(
                ctx,
                &host_id,
                file,
                orb,
                label,
                false,
                orb_spring,
                feel.z_lift,
            ));
        }
    }

    // Layer 5: Orbiting Agent Beacons
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for beacon in &well.beacons {
            if !in_view_pt(beacon.x, beacon.y, beacon.w) {
                continue;
            }
            if let Some(agent) = agent_by_id.get(beacon.agent_id.as_str()) {
                canvas = canvas.child(build_orbit_agent_beacon(
                    ctx,
                    h,
                    agent,
                    beacon,
                    feel.beacon_spring,
                    feel.beacon_tilt,
                    feel.z_lift,
                ));
            }
        }
    }

    // Layer 6: Promoted Hovered / Docked-Inspected Nameplate on top of everything
    for (file, orb, orb_spring, z_lift) in promoted_plates {
        let label = render_names
            .get(&file.path)
            .map(String::as_str)
            .unwrap_or(&file.filename);
        canvas = canvas.child(build_equatorial_nameplate(
            ctx, &host_id, file, orb, label, true, orb_spring, z_lift,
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

    // Interactive semantic spatial stage on single-host Orbital view:
    // - Wheel / pinch zooms organically around cursor while keeping HUD text crisp at 1x,
    //   blooming orbs apart and unmasking hidden labels & clone similarity pills.
    // - Drag empty space (or well interior when zoomed) pans 1:1; double-click or `0` glides home.
    let stage_body = if !ctx.in_all_zone {
        let scale_pct = (zoom_scale * 100.0).round() as i32;
        let dirty = !cam.is_default() || has_offsets;
        let pan_cursor = if cam.is_dragging() {
            Cursor::Grabbing
        } else if !cam.is_default() || canvas_h > canvas_avail_h + 2.0 {
            Cursor::Grab
        } else {
            Cursor::Default
        };
        let zoom_hud = build_zoom_controls(pal, scale_pct, dirty);
        el().key(format!("zoom-stage-wrap-{host_id}"))
            .w(ctx.stage_w)
            .h(canvas_avail_h)
            .clip_soft(0.0)
            .fill(Color::TRANSPARENT)
            .cursor(pan_cursor)
            .on_wheel(|st: &mut AppState, ev: WheelEvent, tx: &mut Tx| {
                st.active_camera_mut().handle_wheel(ev, tx)
            })
            .on_magnify(|st: &mut AppState, ev: MagnifyEvent, tx: &mut Tx| {
                st.active_camera_mut().handle_magnify(ev, tx)
            })
            .on_drag(|st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                if st.active_camera_mut().handle_drag(d, tx) {
                    st.reset_active_zoom(tx);
                }
            })
            .child(canvas)
            .child(
                el().key(format!("zoom-hud-pos-{host_id}"))
                    .absolute(
                        (ctx.stage_w - 178.0).max(8.0),
                        (canvas_avail_h - 38.0).max(8.0),
                    )
                    .paint_order(70)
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

fn offset_well(well: &mut PlacedRepoWell, dx: f32, dy: f32) {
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

fn project_wells_for_camera(
    wells: &mut [PlacedRepoWell],
    cam: &crate::orbit::camera::OrbitCamera,
    file_by_path: &HashMap<&str, &FileNode>,
    display_names: &HashMap<String, String>,
    stage_w: f32,
    stage_h: f32,
    is_focused: bool,
) {
    let scale = cam.scale();
    let orb_r_scale = cam.orb_radius_scale();
    let zoom_changed = (scale - 1.0).abs() > 0.01;
    for well in wells.iter_mut() {
        let [sx, sy] = cam.project([well.cx, well.cy]);
        well.cx = sx;
        well.cy = sy;
        well.radius = (well.radius * scale).clamp(64.0, 2400.0);

        // Keep repo crest cleanly above top rim (unified with `compute_crest_rect`), gently
        // pinned at top viewport edge only when zoomed deep inside a well.
        let mut crest_x =
            (well.cx - well.crest_w * 0.5).clamp(10.0, (stage_w - well.crest_w - 10.0).max(10.0));
        let mut crest_y = well.cy - well.radius - well.crest_h - 8.0;
        let well_visible_v = well.cy + well.radius > 78.0 && well.cy - well.radius < stage_h - 36.0;
        let well_visible_h = well.cx + well.radius > 36.0 && well.cx - well.radius < stage_w - 36.0;
        if zoom_changed && well_visible_v && well_visible_h && crest_y < 8.0 {
            crest_y = 8.0;
            crest_x = crest_x.clamp(8.0, (stage_w - well.crest_w - 8.0).max(8.0));
        }
        well.crest_x = crest_x;
        well.crest_y = crest_y;

        for orb in &mut well.orbs {
            let [ox, oy] = cam.project([orb.cx, orb.cy]);
            orb.cx = ox;
            orb.cy = oy;
            orb.r = (orb.r * orb_r_scale).clamp(6.0, 68.0);
            if zoom_changed {
                if let Some(f) = file_by_path.get(orb.path.as_str()) {
                    let label = display_names
                        .get(&f.path)
                        .map(String::as_str)
                        .unwrap_or(&f.filename);
                    let target_tier = if scale >= 1.25 && orb.is_mutation {
                        LabelTier::Full
                    } else if scale < 0.74 || orb.label_tier == LabelTier::HoverOnly {
                        LabelTier::Compact
                    } else {
                        orb.label_tier
                    };
                    let (lw, lh) =
                        estimate_nameplate_size(f, label, target_tier, orb.is_mutation, stage_w);
                    orb.label_w = lw;
                    orb.label_h = lh;
                }
            } else {
                let [lx, ly] = cam.project([orb.label_x, orb.label_y]);
                orb.label_x = lx;
                orb.label_y = ly;
            }
        }
        for beacon in &mut well.beacons {
            let [bx, by] = cam.project([beacon.x, beacon.y]);
            beacon.x = bx;
            beacon.y = by;
        }
        if scale < 0.92 {
            well.sectors.clear();
        } else {
            for sec in &mut well.sectors {
                let [tx, ty] = cam.project([sec.x, sec.y]);
                sec.x = tx;
                sec.y = ty;
            }
        }
    }

    if zoom_changed {
        place_global_labels_for_zoom(wells, stage_w, stage_h, is_focused, scale);
    }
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
    ((label_chars + sub_chars + extra_chars) as f32 * 7.6 + 58.0).clamp(142.0, 276.0)
}
