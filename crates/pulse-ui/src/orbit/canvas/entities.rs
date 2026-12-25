use std::collections::HashMap;
use std::sync::Arc;

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::El;

use crate::format::file_matched_id;
use crate::orbit::layout::{LabelTier, PlacedRepoWell};
use crate::orbit::metrics::is_generated_or_lockfile;
use crate::orbit::nodes::{
    FileOrbSpec, NameplateSpec, OrbitBeaconSpec, build_equatorial_nameplate, build_file_orb_node,
    build_orbit_agent_beacon, build_plate_leader_tick,
};
use crate::orbit::orb_drag::{OrbDragFeel, WellPhysicsModel};
use crate::orbit::well::WellDragFeel;
use crate::state::HostRuntime;
use crate::views::stage::StageRenderCtx;

use super::ViewCull;

pub(super) struct EntityLayersInput<'a> {
    pub ctx: StageRenderCtx<'a>,
    pub host: &'a HostRuntime,
    pub placed_wells: &'a [PlacedRepoWell],
    pub well_physics: &'a [Arc<WellPhysicsModel>],
    pub file_by_path: &'a HashMap<&'a str, &'a FileNode>,
    pub agent_by_id: &'a HashMap<&'a str, &'a AgentInfo>,
    pub render_names: &'a HashMap<String, String>,
    pub focused_root: Option<&'a str>,
    pub cull: &'a ViewCull,
}

pub(super) fn add_orbs_beacons_and_plates(mut canvas: El, input: EntityLayersInput<'_>) -> El {
    let EntityLayersInput {
        ctx,
        host: h,
        placed_wells,
        well_physics,
        file_by_path,
        agent_by_id,
        render_names,
        focused_root,
        cull,
    } = input;
    let host_id = &h.config.id;

    // Layer 3: Mass-Scaled Volumetric File Orbs + Displaced Nameplate Leader Ticks
    for (wi, well) in placed_wells.iter().enumerate() {
        let feel = WellDragFeel::for_repo(ctx.s, host_id, &well.root, ctx.now, ctx.reduced_motion);
        for (oi, orb) in well.orbs.iter().enumerate() {
            let is_drag_target = ctx.s.orb_drag.as_ref().is_some_and(|d| {
                d.host_id == *host_id
                    && d.path == orb.path
                    && (d.dragging || d.released_ms.is_none())
            });
            if !is_drag_target && !cull.in_view(orb.cx, orb.cy, orb.r + 48.0) {
                continue;
            }
            if let Some(file) = file_by_path.get(orb.path.as_str()) {
                let base_spring =
                    feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
                let orb_feel = OrbDragFeel::for_orb(
                    ctx.s,
                    host_id,
                    &well.root,
                    &file.path,
                    ctx.now,
                    ctx.reduced_motion,
                    base_spring,
                );
                let drag_ctx = (!ctx.in_all_zone).then(|| (Arc::clone(&well_physics[wi]), oi));
                canvas = canvas.child(build_file_orb_node(FileOrbSpec {
                    ctx,
                    host_id,
                    file,
                    orb,
                    orb_feel,
                    drag_ctx,
                    z_lift: feel.z_lift,
                }));
                if let Some(tick) = build_plate_leader_tick(
                    ctx,
                    host_id,
                    file,
                    orb,
                    orb_feel.spring,
                    feel.z_lift + orb_feel.z_boost,
                ) {
                    canvas = canvas.child(tick);
                }
            }
        }
    }

    // Layer 4a: Persistent Equatorial HUD Transponder Nameplates (collision-free)
    let mut promoted_plates = Vec::new();
    for (wi, well) in placed_wells.iter().enumerate() {
        let feel = WellDragFeel::for_repo(ctx.s, host_id, &well.root, ctx.now, ctx.reduced_motion);
        for (oi, orb) in well.orbs.iter().enumerate() {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            let base_spring =
                feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
            let orb_feel = OrbDragFeel::for_orb(
                ctx.s,
                host_id,
                &well.root,
                &file.path,
                ctx.now,
                ctx.reduced_motion,
                base_spring,
            );
            let drag_ctx = (!ctx.in_all_zone).then(|| (Arc::clone(&well_physics[wi]), oi));
            let is_drag_target = ctx.s.orb_drag.as_ref().is_some_and(|d| {
                d.host_id == *host_id
                    && d.path == file.path
                    && (d.dragging || d.released_ms.is_none())
            });
            let hovered = ctx
                .s
                .hovered_file
                .as_ref()
                .is_some_and(|(hid, p)| hid == host_id && p == &file.path);
            let inspected_docked = ctx.is_docked
                && ctx.inspected_id == Some(file_matched_id(host_id, &file.path).as_str());
            if hovered || inspected_docked || orb_feel.grabbed || is_drag_target {
                if is_drag_target || cull.in_view(orb.cx, orb.cy, 220.0) {
                    promoted_plates.push((file, orb, orb_feel, drag_ctx, feel.z_lift));
                }
                continue;
            }
            if orb.label_tier == LabelTier::HoverOnly
                || !cull.in_view(orb.label_x, orb.label_y, 200.0)
            {
                continue;
            }
            let label = render_names
                .get(&file.path)
                .map(String::as_str)
                .unwrap_or(&file.filename);
            canvas = canvas.child(build_equatorial_nameplate(NameplateSpec {
                ctx,
                host_id,
                file,
                orb,
                display_label: label,
                promoted: false,
                orb_feel,
                drag_ctx,
                z_lift: feel.z_lift,
            }));
        }
    }

    // Layer 5: Orbiting Agent Beacons
    for well in placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, host_id, &well.root, ctx.now, ctx.reduced_motion);
        for beacon in &well.beacons {
            if !cull.in_view(beacon.x, beacon.y, beacon.w) {
                continue;
            }
            if let Some(agent) = agent_by_id.get(beacon.agent_id.as_str()) {
                let mut blocked_total = 0usize;
                let mut any_err = false;
                for aid in std::iter::once(&beacon.agent_id).chain(beacon.extra_agent_ids.iter()) {
                    if let Some(ag) = agent_by_id.get(aid.as_str()) {
                        if ag.status == AgentStatus::Blocked {
                            blocked_total += 1;
                        }
                        if ag.bash_error_streak > 0
                            || (ag.status == AgentStatus::Working
                                && ag.last_exit_code.is_some_and(|c| c != 0))
                        {
                            any_err = true;
                        }
                    }
                }
                let focus_repo_on_click = (focused_root.is_none()
                    && !beacon.extra_agent_ids.is_empty())
                .then(|| well.root.clone());
                canvas = canvas.child(build_orbit_agent_beacon(OrbitBeaconSpec {
                    ctx,
                    host: h,
                    agent,
                    beacon,
                    blocked_total,
                    any_err,
                    focus_repo_on_click,
                    frame_spring: feel.beacon_spring,
                    tilt: feel.beacon_tilt,
                    z_lift: feel.z_lift,
                }));
            }
        }
    }

    // Layer 6: Promoted Hovered / Dragged / Docked-Inspected Nameplate on top of everything
    for (file, orb, orb_feel, drag_ctx, z_lift) in promoted_plates {
        let label = render_names
            .get(&file.path)
            .map(String::as_str)
            .unwrap_or(&file.filename);
        canvas = canvas.child(build_equatorial_nameplate(NameplateSpec {
            ctx,
            host_id,
            file,
            orb,
            display_label: label,
            promoted: true,
            orb_feel,
            drag_ctx,
            z_lift,
        }));
    }

    canvas
}
