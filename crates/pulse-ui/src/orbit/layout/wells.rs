use std::f32::consts::TAU;

use super::{LocalWell, WellFootprint, well_footprint};

pub(super) fn pack_repo_wells(
    local_wells: &[LocalWell],
    stage_w: f32,
    stage_h: f32,
    vertical_mode: bool,
) -> (Vec<(f32, f32)>, bool) {
    let n = local_wells.len();
    if n == 1 {
        return (vec![(0.0, 0.0)], false);
    }

    let fps: Vec<WellFootprint> = local_wells
        .iter()
        .map(|w| well_footprint(w, stage_w))
        .collect();

    if vertical_mode {
        let mut centers = Vec::with_capacity(n);
        let mut y = 0.0f32;
        for (i, fp) in fps.iter().enumerate() {
            if i > 0 {
                y += fps[i - 1].bot_h + fp.top_h + 26.0;
            }
            let stagger = if stage_w < 780.0 {
                0.0
            } else {
                let slack = ((stage_w * 0.5) - fp.half_w - 22.0).clamp(0.0, 18.0);
                if i % 2 == 0 { -slack } else { slack }
            };
            centers.push((stagger, y));
        }
        return (centers, true);
    }

    let avail_w = (stage_w - 40.0).max(320.0);
    if n == 2 {
        let gap_x = 34.0;
        let total_w = (fps[0].half_w + fps[1].half_w) * 2.0 + gap_x + 32.0;
        if total_w <= stage_w * 1.18 {
            let d = (fps[0].half_w + fps[1].half_w + gap_x) * 0.5;
            return (vec![(-d, -8.0), (d, 10.0)], false);
        }
        let dy = (fps[0].bot_h + fps[1].top_h + 34.0) * 0.5;
        return (vec![(-16.0, -dy), (16.0, dy)], true);
    }

    // For 6+ active repos in landscape, pack directly into a balanced multi-column widescreen
    // constellation so the entire monitor width is utilized with zero crest/beacon pileups.
    if n >= 6 {
        return (pack_widescreen_masonry(local_wells, &fps, avail_w), true);
    }

    // Landscape 3–5 wells: footprint-aware widescreen elliptical pack (clears both membranes
    // and repo crest/beacon halos, biased horizontally across 16:9 screens).
    let aspect = (stage_w / stage_h.max(320.0)).clamp(1.25, 2.35);
    let mut centers = Vec::with_capacity(n);
    centers.push((0.0, 0.0));
    for i in 1..n {
        let ri = local_wells[i].radius;
        let fpi = fps[i];
        let mut best = (0.0f32, 0.0f32);
        let mut best_score = f32::MAX;
        for step in 0..72 {
            let ang = (step as f32 / 72.0) * TAU;
            let ca = ang.cos();
            let sa = ang.sin();
            let mut dist = local_wells[0].radius + ri + 52.0;
            for _ in 0..28 {
                let cx = ca * dist;
                let cy = sa * dist;
                let mut bumped = false;
                for j in 0..i {
                    let (ox, oy) = centers[j];
                    let fpj = fps[j];
                    let dx = cx - ox;
                    let dy = cy - oy;
                    let need_r = ri + local_wells[j].radius + 44.0;
                    let cur = dx.hypot(dy);
                    if cur < need_r {
                        dist += need_r - cur + 2.0;
                        bumped = true;
                        continue;
                    }
                    let min_x_sep = fpi.half_w + fpj.half_w + 14.0;
                    let overlap_y = if cy >= oy {
                        (oy + fpj.bot_h + 14.0) - (cy - fpi.top_h)
                    } else {
                        (cy + fpi.bot_h + 14.0) - (oy - fpj.top_h)
                    };
                    let overlap_x = min_x_sep - dx.abs();
                    if overlap_x > 0.0 && overlap_y > 0.0 {
                        let tx = if ca.abs() > 0.12 && dx * ca >= -1.0 {
                            overlap_x / ca.abs()
                        } else {
                            f32::MAX
                        };
                        let ty = if sa.abs() > 0.12 && dy * sa >= -1.0 {
                            overlap_y / sa.abs()
                        } else {
                            f32::MAX
                        };
                        let step_out = tx.min(ty).min(overlap_x.max(overlap_y)) + 6.0;
                        dist += step_out;
                        bumped = true;
                    }
                }
                if !bumped {
                    break;
                }
            }
            let cx = ca * dist;
            let cy = sa * dist;
            let score = (cy * aspect * 1.15).powi(2) + cx.powi(2);
            if score < best_score {
                best_score = score;
                best = (cx, cy);
            }
        }
        centers.push(best);
    }

    let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
    for (fp, &(cx, _)) in fps.iter().zip(centers.iter()) {
        min_x = min_x.min(cx - fp.half_w);
        max_x = max_x.max(cx + fp.half_w);
    }
    if (max_x - min_x) * 0.80 > avail_w {
        return (pack_widescreen_masonry(local_wells, &fps, avail_w), true);
    }

    (centers, false)
}

/// Distributes 4–12+ wells across 2–5 balanced orbital lanes spanning the full widescreen width,
/// sizing each column from its true widest well footprint so large + small wells never overlap,
/// and staggering lanes center-first so the hottest repo claims visual prominence.
fn pack_widescreen_masonry(
    local_wells: &[LocalWell],
    fps: &[WellFootprint],
    avail_w: f32,
) -> Vec<(f32, f32)> {
    let n = local_wells.len();
    let max_cols = if avail_w >= 2100.0 {
        5
    } else if avail_w >= 1660.0 {
        4
    } else if avail_w >= 1120.0 {
        3
    } else {
        2
    };
    let avg_w = (fps.iter().map(|fp| fp.half_w * 2.0).sum::<f32>() / (n.max(1) as f32)).max(220.0);
    let mut cols = ((avail_w / (avg_w + 22.0)).floor() as usize)
        .clamp(2, max_cols)
        .min(n.max(1));

    const LANE_GAP: f32 = 24.0;
    loop {
        let base_staggers: &[f32] = match cols {
            2 => &[0.0, 32.0],
            3 => &[24.0, 0.0, 18.0],
            4 => &[28.0, 0.0, 14.0, 42.0],
            _ => &[34.0, 12.0, 0.0, 16.0, 40.0],
        };
        let mut col_y: Vec<f32> = (0..cols)
            .map(|c| base_staggers[c % base_staggers.len()])
            .collect();
        let mut col_max_hw = vec![0.0_f32; cols];
        let mut assigned: Vec<(usize, f32, usize)> = Vec::with_capacity(n);
        let mut col_counts = vec![0usize; cols];

        for fp in fps {
            let mut best_c = 0usize;
            let mut best_y = f32::MAX;
            for (c, &cy_base) in col_y.iter().enumerate() {
                let cy_est = cy_base + fp.top_h;
                if cy_est < best_y - 0.5 {
                    best_y = cy_est;
                    best_c = c;
                }
            }
            let cy = col_y[best_c] + fp.top_h;
            let row_idx = col_counts[best_c];
            assigned.push((best_c, cy, row_idx));
            col_max_hw[best_c] = col_max_hw[best_c].max(fp.half_w);
            col_y[best_c] = cy + fp.bot_h + 24.0;
            col_counts[best_c] += 1;
        }

        let needed_w: f32 = col_max_hw.iter().map(|&hw| hw * 2.0).sum::<f32>()
            + LANE_GAP * (cols.saturating_sub(1) as f32);
        if cols > 2 && needed_w * 0.76 > avail_w {
            cols -= 1;
            continue;
        }

        let extra_per_gap = if cols > 1 && avail_w > needed_w {
            ((avail_w - needed_w) / (cols as f32)).min(88.0)
        } else {
            0.0
        };
        let eff_gap = LANE_GAP + extra_per_gap;
        let total_w = col_max_hw.iter().map(|&hw| hw * 2.0).sum::<f32>()
            + eff_gap * (cols.saturating_sub(1) as f32);

        let mut lane_cx = vec![0.0_f32; cols];
        let mut cursor_x = -total_w * 0.5;
        for c in 0..cols {
            lane_cx[c] = cursor_x + col_max_hw[c];
            cursor_x += col_max_hw[c] * 2.0 + eff_gap;
        }

        return assigned
            .into_iter()
            .zip(fps.iter())
            .map(|((c, cy, row_idx), fp)| {
                let slack = (col_max_hw[c] - fp.half_w).clamp(0.0, 20.0);
                let jitter_x = if (row_idx + c).is_multiple_of(2) {
                    -slack * 0.42
                } else {
                    slack * 0.42
                };
                (lane_cx[c] + jitter_x, cy)
            })
            .collect();
    }
}
