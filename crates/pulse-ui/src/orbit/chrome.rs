use std::f32::consts::PI;

use super::layout::PlacedRepoWell;

/// Semantic level-of-detail tier for a repo well's header crest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrestMode {
    /// Standard/large well at >= 85% zoom: full chrome (`⋮⋮`, name, branch, counts, bloat, `+N`, `Tree ↗`).
    Full,
    /// Small 1–2 file well at >= 85% zoom: sleek proportional crest with compact `↗` trigger.
    Compact,
    /// Zoomed-out overview (`< 85%`): radar-clean pill (`• name · N · ▲B`) so zooming out reduces clutter.
    Overview,
}

#[derive(Clone, Copy)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn from_xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    fn from_center(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self {
            x0: cx - w * 0.5,
            y0: cy - h * 0.5,
            x1: cx + w * 0.5,
            y1: cy + h * 0.5,
        }
    }

    fn overlap_area(self, other: Self, pad_x: f32, pad_y: f32) -> f32 {
        let ox = (self.x1 + pad_x).min(other.x1) - (self.x0 - pad_x).max(other.x0);
        let oy = (self.y1 + pad_y).min(other.y1) - (self.y0 - pad_y).max(other.y0);
        if ox > 0.0 && oy > 0.0 { ox * oy } else { 0.0 }
    }

    fn intersects_viewport(self, stage_w: f32, canvas_h: f32) -> bool {
        self.x1 > -12.0 && self.x0 < stage_w + 12.0 && self.y1 > -12.0 && self.y0 < canvas_h + 12.0
    }
}

pub fn choose_crest_mode(well_radius: f32, compact_well: bool, zoom_scale: f32) -> CrestMode {
    if zoom_scale < 0.85 {
        CrestMode::Overview
    } else if compact_well || well_radius < 128.0 {
        CrestMode::Compact
    } else {
        CrestMode::Full
    }
}

pub struct CrestSizeSpec<'a> {
    pub repo_name: &'a str,
    pub branch: Option<&'a str>,
    pub bloated_count: usize,
    pub hidden_labels: usize,
    pub has_bulk: bool,
    pub has_tidy: bool,
    pub in_all_zone: bool,
    pub well_radius: f32,
    pub mode: CrestMode,
    pub stage_w: f32,
}

pub fn estimate_crest_size(spec: CrestSizeSpec<'_>) -> (f32, f32) {
    let CrestSizeSpec {
        repo_name,
        branch,
        bloated_count,
        hidden_labels,
        has_bulk,
        has_tidy,
        in_all_zone,
        well_radius,
        mode,
        stage_w,
    } = spec;
    let max_stage_w = (stage_w - 20.0).max(160.0);
    match mode {
        CrestMode::Overview => {
            // TYPE_HUD_BOLD (12.5px) + compact count + optional bloat/tidy
            let name_px = (repo_name.chars().count().min(18) as f32) * 7.8;
            let count_px = 30.0;
            let bloat_px = if bloated_count > 0 { 42.0 } else { 0.0 };
            let tidy_px = if has_tidy { 64.0 } else { 0.0 };
            let w = (name_px + count_px + bloat_px + tidy_px + 42.0).clamp(118.0, max_stage_w);
            (w, 30.0)
        }
        CrestMode::Compact => {
            // TYPE_FILE (14px) + optional grip + count + optional bloat/more/bulk/tidy + `↗`
            let grip_px = if in_all_zone { 0.0 } else { 18.0 };
            let name_px = (repo_name.chars().count().min(18) as f32) * 8.8;
            let count_px = 64.0;
            let bloat_px = if bloated_count > 0 { 46.0 } else { 0.0 };
            let more_px = if hidden_labels > 0 { 46.0 } else { 0.0 };
            let bulk_px = if has_bulk { 86.0 } else { 0.0 };
            let tidy_px = if has_tidy { 68.0 } else { 0.0 };
            let w = (grip_px + name_px + count_px + bloat_px + more_px + bulk_px + tidy_px + 84.0)
                .clamp(174.0, max_stage_w);
            (w, 32.0)
        }
        CrestMode::Full => {
            // TYPE_REPO (16px) + optional grip + branch + count + bloat + more + bulk + tidy + `Tree ↗`
            let grip_px = if in_all_zone { 0.0 } else { 20.0 };
            let show_branch = branch.is_some_and(|b| !b.is_empty()) && well_radius >= 165.0;
            let branch_px = if show_branch {
                branch.unwrap_or("").chars().count().min(16) as f32 * 7.4 + 26.0
            } else {
                0.0
            };
            let name_px = (repo_name.chars().count().min(22) as f32) * 9.8;
            let bloat_px = if bloated_count > 0 { 96.0 } else { 0.0 };
            let more_px = if hidden_labels > 0 { 74.0 } else { 0.0 };
            let bulk_px = if has_bulk { 90.0 } else { 0.0 };
            let tidy_px = if has_tidy { 74.0 } else { 0.0 };
            let w =
                (grip_px + name_px + branch_px + bloat_px + more_px + bulk_px + tidy_px + 204.0)
                    .clamp(218.0, max_stage_w);
            (w, 34.0)
        }
    }
}

pub struct ChromeResolveOpts<'a> {
    pub stage_w: f32,
    pub canvas_h: f32,
    pub zoom_scale: f32,
    pub cull_viewport: bool,
    pub allow_top_crest_pin: bool,
    pub in_all_zone: bool,
    pub has_tidy: &'a [bool],
}

/// Global collision-free layout pass for repo crests and orbiting agent beacons across all wells.
///
/// Runs both in base layout (100% zoom) and after camera projection / orb expansion / repo drag
/// so zooming out simplifies crests & folds multi-beacons rather than smashing chrome into overlaps.
pub fn resolve_well_chrome(wells: &mut [PlacedRepoWell], opts: ChromeResolveOpts<'_>) {
    let ChromeResolveOpts {
        stage_w,
        canvas_h,
        zoom_scale,
        cull_viewport,
        allow_top_crest_pin,
        in_all_zone,
        has_tidy,
    } = opts;
    if wells.is_empty() {
        return;
    }

    let overview = zoom_scale < 0.85;
    let zoom_changed = (zoom_scale - 1.0).abs() > 0.01;

    // 1. Update crest mode & exact pixel width/height for every well, and fold multi-beacons on zoom-out.
    for (i, w) in wells.iter_mut().enumerate() {
        let mode = choose_crest_mode(w.radius, w.compact, zoom_scale);
        let tidy = has_tidy.get(i).copied().unwrap_or(false);
        let (cw, ch) = estimate_crest_size(CrestSizeSpec {
            repo_name: &w.repo_name,
            branch: w.branch.as_deref(),
            bloated_count: w.bloated_count,
            hidden_labels: w.hidden_labels,
            has_bulk: w.has_bulk,
            has_tidy: tidy,
            in_all_zone,
            well_radius: w.radius,
            mode,
            stage_w,
        });
        w.crest_mode = mode;
        w.crest_w = cw;
        w.crest_h = ch;

        if overview {
            if w.beacons.len() >= 2 {
                let any_blocked = w.beacons.iter().any(|b| b.blocked);
                let mut first = w.beacons.remove(0);
                first.extra_agent_ids = w.beacons.drain(..).map(|b| b.agent_id).collect();
                first.compact = true;
                first.blocked = any_blocked;
                first.w = if any_blocked { 154.0 } else { 114.0 };
                w.beacons.push(first);
            } else if let Some(b) = w.beacons.first_mut() {
                b.compact = true;
                b.w = b.compact_w.clamp(98.0, (stage_w - 20.0).max(98.0));
            }
        } else {
            for b in &mut w.beacons {
                b.compact = false;
                b.w = b.full_w.clamp(120.0, (stage_w - 20.0).max(120.0));
            }
        }
    }

    // Snapshot well circles so beacons avoid landing directly inside a neighboring well's core.
    let well_circles: Vec<(f32, f32, f32)> = wells.iter().map(|w| (w.cx, w.cy, w.radius)).collect();

    let mut obstacles: Vec<Rect> = Vec::with_capacity(wells.len() * 3 + 1);
    if !in_all_zone {
        // Reserve the bottom-right zoom HUD pill so crests & beacons never sit behind it.
        obstacles.push(Rect::from_xywh(
            (stage_w - 188.0).max(0.0),
            (canvas_h - 46.0).max(0.0),
            188.0,
            46.0,
        ));
    }

    // 2. Place all repo crests in priority order (already sorted hot/large first) with zero overlaps.
    for w in wells.iter_mut() {
        let on_screen = !cull_viewport
            || (w.cx + w.radius > -80.0
                && w.cx - w.radius < stage_w + 80.0
                && w.cy + w.radius > -80.0
                && w.cy - w.radius < canvas_h + 80.0);

        let base_x = w.cx - w.crest_w * 0.5;
        let base_y = w.cy - w.radius - w.crest_h - 8.0;

        if !on_screen {
            w.crest_x = base_x;
            w.crest_y = base_y;
            continue;
        }

        let max_x = (stage_w - w.crest_w - 10.0).max(10.0);
        let max_y = (canvas_h - w.crest_h - 8.0).max(8.0);
        let well_visible_v = w.cy + w.radius > 78.0 && w.cy - w.radius < canvas_h - 36.0;
        let well_visible_h = w.cx + w.radius > 36.0 && w.cx - w.radius < stage_w - 36.0;
        let pin_top = (zoom_changed || allow_top_crest_pin)
            && well_visible_v
            && well_visible_h
            && base_y < 8.0;
        let clamp_to_viewport = !cull_viewport || pin_top;

        let ideal_x = if clamp_to_viewport {
            base_x.clamp(10.0, max_x)
        } else {
            base_x
        };
        let ideal_y = if pin_top {
            8.0
        } else if !cull_viewport {
            base_y.clamp(8.0, max_y)
        } else {
            base_y
        };

        let wr = w.radius;
        let ch = w.crest_h;
        let candidates: [(f32, f32, f32); 9] = [
            (0.0, 0.0, 0.0),
            (0.0, -14.0, 2.0),
            (-wr * 0.28, 0.0, 4.0),
            (wr * 0.28, 0.0, 4.0),
            (0.0, -28.0, 8.0),
            (-wr * 0.50, -8.0, 10.0),
            (wr * 0.50, -8.0, 10.0),
            (0.0, wr * 2.0 + ch + 16.0, 24.0),
            (0.0, 16.0, 32.0),
        ];

        let mut best_x = ideal_x;
        let mut best_y = ideal_y;
        let mut best_cost = f32::MAX;

        for (dx, dy, pref_cost) in candidates {
            let (cx, cy) = if clamp_to_viewport {
                (
                    (ideal_x + dx).clamp(10.0, max_x),
                    (ideal_y + dy).clamp(8.0, max_y),
                )
            } else {
                (ideal_x + dx, ideal_y + dy)
            };
            let rect = Rect::from_xywh(cx, cy, w.crest_w, ch);
            let overlap: f32 = obstacles
                .iter()
                .map(|o| rect.overlap_area(*o, 6.0, 4.0))
                .sum();
            let cost = overlap * 50.0 + pref_cost;
            if cost < best_cost {
                best_cost = cost;
                best_x = cx;
                best_y = cy;
                if overlap <= 0.01 && pref_cost <= 2.0 {
                    break;
                }
            }
        }

        w.crest_x = best_x;
        w.crest_y = best_y;
        let placed = Rect::from_xywh(best_x, best_y, w.crest_w, w.crest_h);
        if !cull_viewport || placed.intersects_viewport(stage_w, canvas_h) {
            obstacles.push(placed);
        }
    }

    // 3. Place orbiting agent beacons globally across all wells with zero crest/beacon collisions.
    const BEACON_H: f32 = 28.0;
    const RIM_ANGLES: [f32; 10] = [
        -PI * 0.78, // 10:30
        -PI * 0.22, // 1:30
        -PI * 0.92, // 9:30
        -PI * 0.08, // 2:30
        PI * 0.86,  // 8:00
        PI * 0.14,  // 4:00
        PI * 0.68,  // 7:00
        PI * 0.32,  // 5:00
        PI,         // 9:00
        0.0,        // 3:00
    ];

    for (wi, w) in wells.iter_mut().enumerate() {
        if w.beacons.is_empty() {
            continue;
        }
        let on_screen = !cull_viewport
            || (w.cx + w.radius > -80.0
                && w.cx - w.radius < stage_w + 80.0
                && w.cy + w.radius > -80.0
                && w.cy - w.radius < canvas_h + 80.0);
        if !on_screen {
            continue;
        }

        let wr = w.radius;
        for (bi, b) in w.beacons.iter_mut().enumerate() {
            let bw = b.w.clamp(96.0, (stage_w - 20.0).max(96.0));
            b.w = bw;
            let half_w = (bw * 0.5 + 8.0).min(stage_w * 0.5);
            let min_y = 18.0;
            let max_y = (canvas_h - 18.0).max(min_y);

            let mut best_pos = (
                w.cx + (-PI * 0.78).cos() * (wr + 6.0),
                w.cy + (-PI * 0.78).sin() * (wr + 6.0),
            );
            if !cull_viewport {
                best_pos.0 = best_pos.0.clamp(half_w, (stage_w - half_w).max(half_w));
                best_pos.1 = best_pos.1.clamp(min_y, max_y);
            }
            let mut best_cost = f32::MAX;

            // Rotate starting angle preference per beacon so 2nd beacon prefers opposite upper rim.
            for (r_idx, &rad_off) in [6.0_f32, 24.0, 42.0].iter().enumerate() {
                let orbit_r = wr + rad_off;
                for a_rank in 0..RIM_ANGLES.len() {
                    let eff_idx = (a_rank + bi) % RIM_ANGLES.len();
                    let a = RIM_ANGLES[eff_idx];
                    let raw_x = w.cx + a.cos() * orbit_r;
                    let raw_y = w.cy + a.sin() * orbit_r;
                    let (bx, by) = if !cull_viewport {
                        (
                            raw_x.clamp(half_w, (stage_w - half_w).max(half_w)),
                            raw_y.clamp(min_y, max_y),
                        )
                    } else {
                        (raw_x, raw_y)
                    };
                    let rect = Rect::from_center(bx, by, bw, BEACON_H);

                    let obs_overlap: f32 = obstacles
                        .iter()
                        .map(|o| rect.overlap_area(*o, 6.0, 4.0))
                        .sum();

                    // Prefer not landing deep inside a neighboring well's membrane.
                    let mut neighbor_pen = 0.0f32;
                    for (oj, &(ocx, ocy, orad)) in well_circles.iter().enumerate() {
                        if oj == wi {
                            continue;
                        }
                        let d = (bx - ocx).hypot(by - ocy);
                        if d < orad + 12.0 {
                            neighbor_pen += (orad + 12.0 - d) * 1.4;
                        }
                    }

                    // Prefer not covering high-priority orbs inside own well.
                    let mut orb_pen = 0.0f32;
                    for o in &w.orbs {
                        let cx = o.cx.clamp(rect.x0, rect.x1);
                        let cy = o.cy.clamp(rect.y0, rect.y1);
                        let d = (o.cx - cx).hypot(o.cy - cy);
                        if d < o.r {
                            orb_pen += (o.r - d) * 0.6;
                        }
                    }

                    let clamp_pen = ((bx - raw_x).abs() + (by - raw_y).abs()) * 0.15;
                    let cost = obs_overlap * 60.0
                        + neighbor_pen
                        + orb_pen
                        + clamp_pen
                        + (r_idx as f32) * 14.0
                        + (a_rank as f32) * 1.5;

                    if cost < best_cost {
                        best_cost = cost;
                        best_pos = (bx, by);
                        if obs_overlap <= 0.01 && neighbor_pen <= 0.01 && r_idx == 0 && a_rank < 2 {
                            break;
                        }
                    }
                }
                if best_cost < 4.0 {
                    break;
                }
            }

            b.x = best_pos.0;
            b.y = best_pos.1;
            let placed = Rect::from_center(b.x, b.y, bw, BEACON_H);
            if !cull_viewport || placed.intersects_viewport(stage_w, canvas_h) {
                obstacles.push(placed);
            }
        }
    }
}
