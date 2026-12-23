use std::time::Duration;

use pulse_protocol::AgentStatus;
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, Phase, Spring, Transition, Tx, el, row, text};

use crate::format::{middle_truncate, repo_matched_id};
use crate::orbit::chrome::CrestMode;
use crate::orbit::layout::{PlacedAgentBeacon, PlacedOrb, PlacedRepoWell, PlacedSector};
use crate::orbit::metrics::{action_heat_rgb, compute_heat, is_bloated_alarm};
use crate::shaders::{AgentTetherUniforms, CurveMode, RepoMembraneUniforms};
use crate::state::selectors::RepoBucket;
use crate::state::{AppState, HostRuntime, RepoDragMotion, now_ms};
use crate::theme::{
    Palette, TYPE_FILE, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO,
    rgb_to_color,
};
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

/// Taut magnetic-glass spring for pickup scale lift & settle rebound.
const JELLY_SCALE_SPRING: Spring = Spring::new(0.36, 0.30);
/// Crisp damped swing spring for repo crest tilt.
const CREST_TILT_SPRING: Spring = Spring::new(0.28, 0.22);
/// Slightly livelier swing spring for orbiting agent satellites (shared with `nodes.rs`).
pub const BEACON_TILT_SPRING: Spring = Spring::new(0.32, 0.28);

/// Per-repo live drag feel: hand-locked membrane + GPU 360° liquid ellipse stretch +
/// mass-weighted gravitational orb slosh + Z-elevation above neighboring wells.
#[derive(Clone, Copy, Debug)]
pub struct WellDragFeel {
    pub grabbed: bool,
    pub wobble_active: bool,
    pub z_lift: i16,
    pub well_spring: Spring,
    pub lift_scale: f32,
    pub stretch: [f32; 2],
    pub crest_tilt: f32,
    pub beacon_spring: Spring,
    pub beacon_tilt: f32,
    pub tether_spring: Spring,
}

impl WellDragFeel {
    pub fn resting() -> Self {
        Self {
            grabbed: false,
            wobble_active: false,
            z_lift: 0,
            well_spring: motion::SNAP,
            lift_scale: 1.0,
            stretch: [0.0, 0.0],
            crest_tilt: 0.0,
            beacon_spring: motion::SNAP,
            beacon_tilt: 0.0,
            tether_spring: motion::SNAP,
        }
    }

    pub fn for_repo(
        s: &AppState,
        host_id: &str,
        repo_root: &str,
        now: u64,
        reduced_motion: bool,
    ) -> Self {
        let Some(m) = s
            .repo_drag_motion
            .get(&(host_id.to_string(), repo_root.to_string()))
        else {
            return Self::resting();
        };
        if reduced_motion {
            return Self {
                grabbed: m.dragging,
                z_lift: if m.dragging { 25 } else { 0 },
                ..Self::resting()
            };
        }
        let recently_released = m
            .released_ms
            .is_some_and(|ts| now.saturating_sub(ts) < 1_100);
        if !m.dragging && !recently_released {
            return Self::resting();
        }
        if m.dragging {
            let mut sx = m.vel[0] / 1250.0;
            let mut sy = m.vel[1] / 1250.0;
            let mag = sx.hypot(sy);
            if mag > 1.0 {
                sx /= mag;
                sy /= mag;
            }
            Self {
                grabbed: true,
                wobble_active: true,
                z_lift: 25,
                well_spring: Spring::new(0.05, 0.0),
                lift_scale: 1.022,
                stretch: [sx, sy],
                crest_tilt: (m.vel[0] / 3200.0).clamp(-0.035, 0.035),
                beacon_spring: Spring::new(0.16, 0.28),
                beacon_tilt: (m.vel[0] / 2500.0).clamp(-0.045, 0.045),
                tether_spring: Spring::new(0.16, 0.24),
            }
        } else {
            Self {
                grabbed: false,
                wobble_active: true,
                z_lift: 25,
                well_spring: Spring::new(0.32, 0.14),
                lift_scale: 1.0,
                stretch: [0.0, 0.0],
                crest_tilt: 0.0,
                beacon_spring: Spring::new(0.30, 0.32),
                beacon_tilt: 0.0,
                tether_spring: Spring::new(0.28, 0.26),
            }
        }
    }

    /// Zoom-invariant mass-weighted orbital spring: light files bob nimbly while 800L+ monoliths
    /// carry heavier inertia without escaping the membrane perimeter.
    pub fn orb_spring(&self, line_count: Option<u32>, is_lockfile: bool) -> Spring {
        if !self.wobble_active {
            return motion::SNAP;
        }
        let mass = if is_lockfile {
            0.10
        } else {
            let lc = line_count.unwrap_or(120) as f32;
            ((lc - 80.0) / 720.0).clamp(0.0, 1.0)
        };
        Spring::new(0.12 + mass * 0.10, 0.20 + mass * 0.12)
    }
}

pub fn add_repo_well_layer(
    canvas: El,
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    well: &PlacedRepoWell,
    bucket: &RepoBucket<'_>,
    is_focused: bool,
    allow_well_drag: bool,
) -> El {
    let pal = ctx.pal;
    let repo_name = bucket.repo_info.map(|r| r.name.clone()).unwrap_or_else(|| {
        well.root
            .rsplit('/')
            .next()
            .unwrap_or(&well.root)
            .to_string()
    });
    let branch = bucket
        .repo_info
        .and_then(|r| r.branch.as_deref())
        .unwrap_or("");

    let mut max_heat: f32 = 0.0;
    let mut hottest_rgb = pal.cyan_rgb;
    let mut bloated_count = 0usize;
    let mut max_lines = 0u32;
    let mut has_fresh = false;
    for f in bucket.mutations.iter().chain(bucket.reads.iter()) {
        let hm = compute_heat(f, ctx.now);
        if hm.heat >= max_heat {
            max_heat = hm.heat;
            hottest_rgb = action_heat_rgb(f, hm.heat, pal);
        }
        if hm.freshness > 0.01 {
            has_fresh = true;
        }
        if is_bloated_alarm(f) {
            bloated_count += 1;
            if let Some(lc) = f.line_count {
                max_lines = max_lines.max(lc);
            }
        }
    }
    let hottest_col = rgb_to_color(hottest_rgb);
    let any_blocked = bucket
        .agents
        .iter()
        .any(|a| a.status == AgentStatus::Blocked);

    let host_id = h.config.id.clone();
    let root_owned = well.root.clone();
    let repo_mid = repo_matched_id(&host_id, &root_owned);

    let feel = WellDragFeel::for_repo(ctx.s, &host_id, &root_owned, ctx.now, ctx.reduced_motion);
    let reduced_motion = ctx.reduced_motion;

    let pad = 22.0;
    let dia = (well.radius + pad) * 2.0;
    let mut well_bg = el()
        .key(format!("well-{}-{}", h.config.id, well.root))
        .absolute(well.cx - well.radius - pad, well.cy - well.radius - pad)
        .size(dia, dia)
        .radius(dia * 0.5)
        .paint_order(-10 + feel.z_lift)
        .frame_motion(feel.well_spring)
        .scale(feel.lift_scale)
        .scale_motion(JELLY_SCALE_SPRING)
        .fill(Color::TRANSPARENT)
        .shader(
            RepoMembraneUniforms {
                heat: max_heat,
                active: has_fresh,
                blocked: any_blocked,
                grabbed: feel.grabbed,
                stretch: feel.stretch,
                tint_rgb: hottest_rgb,
                animate: ctx.animate_gpu && has_fresh,
            }
            .build(pal),
        );
    if allow_well_drag {
        let hid_drag = host_id.clone();
        let rp_drag = root_owned.clone();
        well_bg = well_bg
            .cursor(if feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_repo_drag(st, &hid_drag, &rp_drag, reduced_motion, d, tx);
            });
    }

    let crest_mode = well.crest_mode;
    let is_overview = crest_mode == CrestMode::Overview;
    let is_compact = crest_mode == CrestMode::Compact;

    let hid_focus = host_id.clone();
    let rp_focus = root_owned.clone();
    let mut crest = row()
        .key(format!("crest-{host_id}-{root_owned}"))
        .items_center()
        .gap(if is_overview {
            6.0
        } else if is_compact {
            6.5
        } else {
            8.0
        })
        .px(if is_overview {
            8.0
        } else if is_compact {
            8.5
        } else {
            10.0
        })
        .py(if is_overview {
            3.5
        } else if is_compact {
            4.0
        } else {
            5.0
        })
        .radius(pal.radii.pill)
        .fill(pal.tint(pal.surface, if pal.dark { 0.96 } else { 0.98 }))
        .border(
            1.0,
            if feel.grabbed {
                pal.accent
            } else if any_blocked {
                pal.tint(pal.blocked_yellow, 0.72)
            } else {
                pal.tint(hottest_col, if max_heat > 0.55 { 0.48 } else { 0.28 })
            },
        );
    if !ctx.in_all_zone && !is_focused && !is_overview {
        let hid_crest_drag = host_id.clone();
        let rp_crest_drag = root_owned.clone();
        crest = crest
            .cursor(if feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_repo_drag(st, &hid_crest_drag, &rp_crest_drag, reduced_motion, d, tx);
            })
            .child(text("⋮⋮").font(TYPE_MICRO).color(if feel.grabbed {
                pal.accent
            } else {
                pal.tint(pal.fg_dim, 0.72)
            }));
    }
    let name_cap = if is_overview || is_compact { 18 } else { 22 };
    let name_font = if is_overview {
        TYPE_HUD_BOLD
    } else if is_compact {
        TYPE_FILE
    } else {
        TYPE_REPO
    };
    if is_overview {
        // In zoomed-out Overview mode, the entire compact radar pill is a crisp focus trigger.
        crest = crest
            .hover_fill(pal.surface_elevated)
            .press_scale(0.97)
            .motion(motion::SNAP)
            .on_press(move |st: &mut AppState, tx: &mut Tx| {
                if is_focused {
                    st.clear_focused_repo(tx);
                } else {
                    st.focus_repo(hid_focus.clone(), rp_focus.clone(), tx);
                }
            })
            .child(status_dot(6.0, hottest_col))
            .child(
                text(middle_truncate(&repo_name, name_cap))
                    .font(name_font)
                    .color(pal.fg),
            );
    } else {
        crest = crest.child(
            row()
                .items_center()
                .gap(7.0)
                .px(3.0)
                .py(1.0)
                .radius(pal.radii.control)
                .hover_fill(pal.tint(pal.surface_alt, 0.85))
                .press_scale(0.97)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    if is_focused {
                        st.clear_focused_repo(tx);
                    } else {
                        st.focus_repo(hid_focus.clone(), rp_focus.clone(), tx);
                    }
                })
                .child(status_dot(7.0, hottest_col))
                .child(
                    text(middle_truncate(&repo_name, name_cap))
                        .font(name_font)
                        .color(pal.fg),
                ),
        );
    }
    if pal.radii.pill > 0.0 {
        crest = crest.continuous_corners();
    }

    let show_branch = crest_mode == CrestMode::Full && !branch.is_empty() && well.radius >= 165.0;
    if show_branch {
        let sb = if branch.chars().count() > 16 {
            format!("{}…", branch.chars().take(15).collect::<String>())
        } else {
            branch.to_string()
        };
        crest = crest.child(text(format!("⎇ {sb}")).font(TYPE_MONO).color(pal.muted));
    }
    if !bucket.mutations.is_empty() {
        let cnt_txt = if is_overview {
            format!("{}", bucket.mutations.len())
        } else {
            format!("{} edited", bucket.mutations.len())
        };
        crest = crest.child(text(cnt_txt).font(TYPE_MONO).color(pal.fg_dim));
    } else if !bucket.reads.is_empty() {
        let cnt_txt = if is_overview {
            format!("{}r", bucket.reads.len())
        } else {
            format!("{} read", bucket.reads.len())
        };
        crest = crest.child(text(cnt_txt).font(TYPE_MONO).color(pal.read_cyan));
    }
    if bloated_count > 0 {
        let bloat_txt = if crest_mode == CrestMode::Full {
            format!("▲ {bloated_count} >400L")
        } else {
            format!("▲ {bloated_count}")
        };
        crest = crest.child(
            text(bloat_txt)
                .font(TYPE_MONO_NUM)
                .color(pal.bloat_color(max_lines)),
        );
    }
    if !is_overview && well.hidden_labels > 0 {
        let hid_more = host_id.clone();
        let rp_more = root_owned.clone();
        let mid_more = repo_mid.clone();
        crest = crest.child(
            row()
                .key(format!("more-btn-{host_id}-{root_owned}"))
                .px(6.0)
                .py(1.5)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.surface_alt, 0.72))
                .hover_fill(pal.surface_elevated)
                .press_scale(0.96)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    if is_focused {
                        st.open_folder_inspector(
                            hid_more.clone(),
                            rp_more.clone(),
                            mid_more.clone(),
                            tx,
                        );
                    } else {
                        st.focus_repo(hid_more.clone(), rp_more.clone(), tx);
                    }
                })
                .child(
                    text(if is_compact {
                        format!("+{}", well.hidden_labels)
                    } else {
                        format!("+{} more", well.hidden_labels)
                    })
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
                ),
        );
    }
    if !is_overview
        && let Some(&(bulk_count, bulk_ts)) = h.bulk_notices.get(&well.root)
        && ctx.now.saturating_sub(bulk_ts) <= 20_000
    {
        crest = crest.child(
            row()
                .px(6.0)
                .py(1.5)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.blocked_yellow, 0.16))
                .child(
                    text(format!("⚡ {bulk_count} bulk"))
                        .font(TYPE_MONO)
                        .color(pal.blocked_yellow),
                ),
        );
    }
    let has_repo_orb_offsets = !ctx.in_all_zone
        && well.orbs.iter().any(|o| {
            ctx.s
                .orb_offsets
                .contains_key(&(host_id.clone(), o.path.clone()))
        });
    if has_repo_orb_offsets {
        let hid_tidy = host_id.clone();
        let rp_tidy = root_owned.clone();
        crest = crest.child(
            row()
                .key(format!("tidy-btn-{host_id}-{root_owned}"))
                .px(6.5)
                .py(2.0)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.search_violet, 0.16))
                .border(1.0, pal.tint(pal.search_violet, 0.50))
                .hover_fill(pal.tint(pal.search_violet, 0.28))
                .press_scale(0.96)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.reset_repo_orb_offsets(&hid_tidy, &rp_tidy, tx);
                })
                .child(text("↺ Tidy").font(TYPE_MONO).color(pal.search_violet)),
        );
    }
    if !is_overview {
        let mut tree_btn = row()
            .key(format!("tree-btn-{host_id}-{root_owned}"))
            .px(if is_compact { 5.5 } else { 7.0 })
            .py(2.0)
            .radius(pal.radii.control)
            .fill(pal.tint(pal.surface_alt, if pal.dark { 0.65 } else { 0.78 }))
            .border(1.0, pal.panel_outline)
            .hover_fill(pal.surface_elevated)
            .press_scale(0.96)
            .motion(motion::SNAP)
            .on_press({
                let hid = host_id.clone();
                let rp = root_owned.clone();
                let mid = repo_mid.clone();
                move |st: &mut AppState, tx: &mut Tx| {
                    st.open_folder_inspector(hid.clone(), rp.clone(), mid.clone(), tx);
                }
            })
            .child(
                text(if is_compact { "↗" } else { "Tree ↗" })
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
            );
        if ctx.inspected_id != Some(repo_mid.as_str()) {
            tree_btn = tree_btn
                .matched(repo_mid)
                .matched_in_place()
                .matched_motion(motion::MORPH);
        }
        crest = crest.child(tree_btn);
    }

    let crest_wrap = el()
        .key(format!("crest-wrap-{host_id}-{root_owned}"))
        .absolute(well.crest_x, well.crest_y)
        .w(well.crest_w)
        .paint_order(15 + feel.z_lift)
        .frame_motion(feel.well_spring)
        .rotate(feel.crest_tilt)
        .rotate_motion(CREST_TILT_SPRING)
        .center()
        .child(crest);

    let mut out = canvas.child(well_bg).child(crest_wrap);
    for (idx, sec) in well.sectors.iter().enumerate() {
        out = out.child(build_sector_tick(
            &host_id,
            &root_owned,
            idx,
            sec,
            feel.well_spring,
            feel.z_lift,
            pal,
        ));
    }
    out
}

fn build_sector_tick(
    host_id: &str,
    repo_root: &str,
    idx: usize,
    sec: &PlacedSector,
    frame_spring: Spring,
    z_lift: i16,
    pal: &Palette,
) -> El {
    el().key(format!("sec-{host_id}-{repo_root}-{idx}"))
        .absolute(sec.x - sec.w * 0.5, sec.y - 8.0)
        .w(sec.w)
        .paint_order(-5 + z_lift)
        .frame_motion(frame_spring)
        .center()
        .child(text(&sec.display).font(TYPE_MICRO).color(if sec.is_sprawl {
            pal.tint(pal.edit_amber, 0.85)
        } else {
            pal.tint(pal.muted, 0.55)
        }))
}

#[allow(clippy::too_many_arguments)]
pub fn build_agent_tether(
    host_id: &str,
    agent_id: &str,
    beacon: &PlacedAgentBeacon,
    target: &PlacedOrb,
    well: &PlacedRepoWell,
    rgb: [f32; 3],
    intensity: f32,
    animated: bool,
    mode: CurveMode,
    frame_spring: Spring,
    z_lift: i16,
) -> El {
    let mid_x = (beacon.x + target.cx) * 0.5;
    let mid_y = (beacon.y + target.cy) * 0.5;
    let ctrl_x = mid_x + (well.cx - mid_x) * 0.28;
    let ctrl_y = mid_y + (well.cy - mid_y) * 0.28;

    let pad = 16.0;
    let min_x = beacon.x.min(target.cx).min(ctrl_x) - pad;
    let min_y = beacon.y.min(target.cy).min(ctrl_y) - pad;
    let max_x = beacon.x.max(target.cx).max(ctrl_x) + pad;
    let max_y = beacon.y.max(target.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(16.0);
    let h = (max_y - min_y).max(16.0);

    el().key(format!("tether-{host_id}-{agent_id}-{}", target.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(-2 + z_lift)
        .frame_motion(frame_spring)
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(beacon.x - min_x) / w, (beacon.y - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(target.cx - min_x) / w, (target.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated,
                mode,
                tension: 0.0,
                release_t: -1.0,
            }
            .build(),
        )
}

/// Computes quadratic Bézier control point for a clone chord (shared by chord shader and pill).
pub fn clone_chord_ctrl(
    a: &PlacedOrb,
    b: &PlacedOrb,
    well: &PlacedRepoWell,
    tension: f32,
    drag_vel: [f32; 2],
) -> (f32, f32) {
    let t_clamped = tension.clamp(0.0, 1.0);
    let mid_x = (a.cx + b.cx) * 0.5;
    let mid_y = (a.cy + b.cy) * 0.5;
    let sag = 0.22 * (1.0 - t_clamped * 0.86);
    let bow_x = (-drag_vel[0] * 0.012 * t_clamped).clamp(-14.0, 14.0);
    let bow_y = (-drag_vel[1] * 0.012 * t_clamped).clamp(-14.0, 14.0);
    (
        mid_x + (well.cx - mid_x) * sag + bow_x,
        mid_y + (well.cy - mid_y) * sag + bow_y,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_clone_chord(
    host_id: &str,
    a: &PlacedOrb,
    b: &PlacedOrb,
    well: &PlacedRepoWell,
    rgb: [f32; 3],
    intensity: f32,
    tension: f32,
    release_t: f32,
    drag_vel: [f32; 2],
    animate_gpu: bool,
    frame_spring: Spring,
    z_lift: i16,
) -> El {
    let t_clamped = tension.clamp(0.0, 1.0);
    // Ease Bézier geometry back to resting sag immediately on release (`release_t >= 0.0`)
    // while keeping peak `t_clamped` for the GPU shader's smooth exponential glow decay.
    let sag_tension = if release_t >= 0.0 { 0.0 } else { t_clamped };
    let (ctrl_x, ctrl_y) = clone_chord_ctrl(a, b, well, sag_tension, drag_vel);

    let pad = 16.0;
    let min_x = a.cx.min(b.cx).min(ctrl_x) - pad;
    let min_y = a.cy.min(b.cy).min(ctrl_y) - pad;
    let max_x = a.cx.max(b.cx).max(ctrl_x) + pad;
    let max_y = a.cy.max(b.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(14.0);
    let h = (max_y - min_y).max(14.0);

    el().key(format!("clone-{host_id}-{}-{}", a.path, b.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(if t_clamped > 0.02 {
            6 + z_lift
        } else {
            2 + z_lift
        })
        .frame_motion(frame_spring)
        .transition(Transition::opacity())
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(a.cx - min_x) / w, (a.cy - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(b.cx - min_x) / w, (b.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated: animate_gpu && (t_clamped > 0.02 || release_t >= 0.0),
                mode: CurveMode::CloneChord,
                tension: t_clamped,
                release_t,
            }
            .build(),
        )
}

/// Compact midpoint violet badge on a clone chord at a collision-checked position `(bx, by)`.
#[allow(clippy::too_many_arguments)]
pub fn build_clone_midpoint_pill(
    host_id: &str,
    a: &PlacedOrb,
    b: &PlacedOrb,
    bx: f32,
    by: f32,
    shared_lines: u32,
    is_stem_twin: bool,
    promoted: bool,
    frame_spring: Spring,
    z_lift: i16,
    pal: &Palette,
) -> El {
    let label = if shared_lines > 0 {
        format!("≈ {shared_lines}L")
    } else if is_stem_twin {
        "≈ twin".to_string()
    } else {
        "≈ dup".to_string()
    };
    let pill_w = 60.0;
    let pill_h = 20.0;
    // Promoted pills sit at 48 (above chords/orbs/resting plates, strictly below active twin
    // plates at 52 and grabbed/hovered plates at 60); resting collision-free pills sit at 9.
    let order = if promoted { 48 } else { 9 + z_lift };
    el().key(format!("clone-pill-{host_id}-{}-{}", a.path, b.path))
        .absolute(bx - pill_w * 0.5, by - pill_h * 0.5)
        .size(pill_w, pill_h)
        .paint_order(order)
        .frame_motion(frame_spring)
        .transition(Transition::opacity())
        .center()
        .child(
            row()
                .px(5.0)
                .py(1.5)
                .radius(pal.radii.pill)
                .fill(pal.tint(
                    pal.bg,
                    if pal.dark {
                        if promoted { 0.96 } else { 0.92 }
                    } else {
                        0.98
                    },
                ))
                .border(
                    if promoted { 1.2 } else { 1.0 },
                    pal.tint(pal.search_violet, if promoted { 0.92 } else { 0.68 }),
                )
                .child(text(label).font(TYPE_MICRO).color(pal.search_violet)),
        )
}

fn apply_repo_drag(
    st: &mut AppState,
    host_id: &str,
    repo_root: &str,
    reduced_motion: bool,
    d: &mut Drag,
    tx: &mut Tx,
) {
    let key = (host_id.to_string(), repo_root.to_string());
    let now = now_ms();
    match d.phase {
        Phase::Down => {
            // Capture origin offset without setting `dragging = true` yet so plain clicks
            // never flash the grab rim or trigger post-release wobble.
            d.data_xy = st.repo_offsets.get(&key).copied().unwrap_or([0.0, 0.0]);
        }
        Phase::Move => {
            let already_moved = st.repo_drag_motion.get(&key).is_some_and(|m| m.moved);
            if !already_moved && d.dx.hypot(d.dy) < 3.0 {
                return;
            }
            let scale = st.active_camera().scale().max(0.25);
            let next = [d.data_xy[0] + d.dx / scale, d.data_xy[1] + d.dy / scale];
            let entry = st
                .repo_drag_motion
                .entry(key.clone())
                .or_insert_with(|| RepoDragMotion {
                    dragging: true,
                    moved: true,
                    vel: [0.0, 0.0],
                    released_ms: None,
                });
            entry.dragging = true;
            entry.moved = true;
            entry.released_ms = None;

            if tx.drag_repeat() {
                // Pointer held still mid-drag: decay stretch & tilt cleanly back to neutral.
                entry.vel = [entry.vel[0] * 0.55, entry.vel[1] * 0.55];
                if entry.vel[0].hypot(entry.vel[1]) < 14.0 {
                    entry.vel = [0.0, 0.0];
                } else if !reduced_motion {
                    tx.drag_repeat_after(Duration::from_millis(24));
                }
            } else {
                let raw_v = d.velocity();
                let vx = if raw_v[0].is_finite() {
                    raw_v[0].clamp(-2200.0, 2200.0)
                } else {
                    0.0
                };
                let vy = if raw_v[1].is_finite() {
                    raw_v[1].clamp(-2200.0, 2200.0)
                } else {
                    0.0
                };
                entry.vel = [
                    entry.vel[0] * 0.52 + vx * 0.48,
                    entry.vel[1] * 0.52 + vy * 0.48,
                ];
                if !reduced_motion && entry.vel[0].hypot(entry.vel[1]) >= 14.0 {
                    tx.drag_repeat_after(Duration::from_millis(24));
                }
            }

            st.repo_offsets.insert(key, next);
            // Rune defaults drag `Phase::Move` to `Commit::Instant`; opt into live springs!
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
        Phase::Up => {
            if d.cancelled {
                if d.data_xy == [0.0, 0.0] {
                    st.repo_offsets.remove(&key);
                } else {
                    st.repo_offsets.insert(key.clone(), d.data_xy);
                }
                st.repo_drag_motion.remove(&key);
                tx.instant();
                return;
            }
            let was_moved = st.repo_drag_motion.get(&key).is_some_and(|m| m.moved);
            if !was_moved {
                if d.clicks == 2 {
                    st.reset_active_zoom(tx);
                }
                return;
            }
            // Subtle screen-space momentum carry using Rune's auto-decaying `d.velocity()`
            // so pausing to aim before release never triggers a phantom fling.
            let raw_v = d.velocity();
            let speed = if raw_v[0].is_finite() && raw_v[1].is_finite() {
                raw_v[0].hypot(raw_v[1])
            } else {
                0.0
            };
            if !reduced_motion && speed > 90.0 {
                let scale = st.active_camera().scale().max(0.25);
                let carry_sx = (raw_v[0] * 0.036).clamp(-24.0, 24.0);
                let carry_sy = (raw_v[1] * 0.036).clamp(-24.0, 24.0);
                let cur = st.repo_offsets.get(&key).copied().unwrap_or(d.data_xy);
                st.repo_offsets.insert(
                    key.clone(),
                    [cur[0] + carry_sx / scale, cur[1] + carry_sy / scale],
                );
            }
            if let Some(m) = st.repo_drag_motion.get_mut(&key) {
                m.dragging = false;
                m.moved = false;
                m.vel = [0.0, 0.0];
                m.released_ms = Some(now);
            }
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_feel_stretches_isotropically_lifts_z_and_weights_orbs_by_lines() {
        let mut st = AppState::new_live();
        let now = now_ms();
        st.repo_drag_motion.insert(
            ("devbox".into(), "/workspace/demo".into()),
            RepoDragMotion {
                dragging: true,
                moved: true,
                vel: [1200.0, 0.0],
                released_ms: None,
            },
        );

        let feel = WellDragFeel::for_repo(&st, "devbox", "/workspace/demo", now, false);
        assert!(feel.grabbed);
        assert!(feel.wobble_active);
        assert_eq!(feel.z_lift, 25);
        assert!(feel.lift_scale > 1.01);
        assert!(
            feel.stretch[0] > 0.8 && feel.stretch[1].abs() < 0.01,
            "horizontal drag should align shader stretch along +X"
        );
        assert!(
            feel.crest_tilt > 0.01,
            "crest should tilt with drag direction"
        );

        let light = feel.orb_spring(Some(60), false);
        let heavy = feel.orb_spring(Some(950), false);
        let lock = feel.orb_spring(Some(1625), true);
        assert!(heavy.duration > light.duration);
        assert!(heavy.bounce > light.bounce);
        assert!(lock.duration < heavy.duration);

        let reduced = WellDragFeel::for_repo(&st, "devbox", "/workspace/demo", now, true);
        assert!(reduced.grabbed);
        assert!(!reduced.wobble_active);
        assert_eq!(reduced.stretch, [0.0, 0.0]);
    }
}
