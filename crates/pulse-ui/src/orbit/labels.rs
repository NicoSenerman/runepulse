use pulse_protocol::{FileNode, PulseAction};

use crate::format::compact_folder_hint;

use super::layout::{LabelTier, PlacedOrb, PlacedRepoWell};
use super::metrics::{
    compute_heat, crossed_threshold, effective_bloat_tier, effective_display_action, is_contested,
    session_line_delta,
};

/// Computes architectural priority for nameplate placement.
/// Contention > monoliths / threshold crossings > thrash loops > 400L+ > live <20s > clones > recent.
pub fn orb_label_priority(file: &FileNode, is_mutation: bool, now_ms: u64) -> f32 {
    let hm = compute_heat(file, now_ms);
    let bt = effective_bloat_tier(file);
    let mut score = hm.heat * 60.0;
    if is_mutation {
        score += 80.0;
    }
    if file.signals.secret_leak_line.is_some() {
        score += 1350.0;
    }
    if is_contested(file) {
        score += 1200.0;
    }
    if file.signals.test_skips_added > 0 || file.signals.test_assertions_dropped > 0 {
        score += 1100.0;
    }
    if bt >= 1.5 {
        score += 1000.0;
    } else if bt >= 0.5 {
        score += 500.0;
    }
    if file.signals.gutted_pct > 0 || file.signals.stub_count > 0 {
        score += 950.0;
    }
    if crossed_threshold(file).is_some() {
        score += 900.0;
    }
    if file.thrash_score >= 50 || file.signals.oscillating {
        score += 650.0;
    }
    if file.signals.escape_delta > 0 {
        score += 600.0;
    }
    if !file.clones.is_empty() {
        score += 360.0;
    }
    if hm.freshness > 0.01 {
        score += 320.0 * hm.freshness;
    }
    if file.touch_count >= 4 {
        score += (file.touch_count as f32).min(12.0) * 18.0;
    }
    if matches!(
        effective_display_action(file),
        PulseAction::Create | PulseAction::Delete
    ) {
        score += 45.0;
    }
    score
}

pub fn estimate_nameplate_size(
    file: &FileNode,
    display_label: &str,
    tier: LabelTier,
    is_mutation: bool,
    stage_w: f32,
) -> (f32, f32) {
    let char_adv = if is_mutation { 8.6 } else { 7.6 };
    let name_px = (display_label.chars().count() as f32) * char_adv;
    let dot_px = 12.0;
    let line_px = if file.line_count.is_some_and(|n| n > 0) {
        64.0
    } else {
        0.0
    };
    let eff = effective_display_action(file);
    let tag_px = if matches!(eff, PulseAction::Create | PulseAction::Delete) {
        48.0
    } else {
        0.0
    };
    let delta_px =
        if eff != PulseAction::Create && session_line_delta(file).is_some_and(|d| d.abs() >= 30) {
            56.0
        } else {
            0.0
        };
    let alarm_px = if is_contested(file) || !file.signals.is_empty() || !file.clones.is_empty() {
        48.0
    } else {
        0.0
    };
    let row1_w = dot_px + name_px + line_px + tag_px + delta_px + alarm_px + 28.0;

    let row2_w = if is_mutation && tier == LabelTier::Full {
        let folder_chars = if !file.folder.is_empty() && !display_label.contains('/') {
            compact_folder_hint(&file.folder).chars().count()
        } else {
            0
        };
        let mut extra_chars = 6usize; // age + spacing
        if file.lines_added > 0 {
            extra_chars += 7;
        }
        if file.lines_removed > 0 {
            extra_chars += 7;
        }
        if file.touch_count > 1 {
            extra_chars += 5;
        }
        (folder_chars + extra_chars) as f32 * 7.5 + 32.0
    } else {
        0.0
    };

    let max_plate_w = (stage_w - 20.0).clamp(140.0, 360.0);
    let w = row1_w.max(row2_w).clamp(116.0, max_plate_w);
    let h = if is_mutation && tier == LabelTier::Full {
        42.0
    } else {
        26.0
    };
    (w, h)
}

#[derive(Clone, Copy)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn from_center(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self {
            x0: cx - w * 0.5,
            y0: cy - h * 0.5,
            x1: cx + w * 0.5,
            y1: cy + h * 0.5,
        }
    }

    fn from_xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + h,
        }
    }

    fn intersects(self, other: Self, pad_x: f32, pad_y: f32) -> bool {
        self.x0 < other.x1 + pad_x
            && self.x1 + pad_x > other.x0
            && self.y0 < other.y1 + pad_y
            && self.y1 + pad_y > other.y0
    }
}

/// Global collision-proof nameplate placer across all repo wells.
/// Treats repo crests and agent beacons as immovable obstacles, places labels strictly in
/// priority order, tries multi-slot anchors and Full→Compact fallback, and demotes excess
/// dense-burst labels cleanly to `HoverOnly` so text never overlaps.
pub fn place_global_labels(
    wells: &mut [PlacedRepoWell],
    stage_w: f32,
    canvas_h: f32,
    is_focused: bool,
) {
    place_global_labels_for_zoom(wells, stage_w, canvas_h, is_focused, 1.0, false);
}

/// Camera-aware collision-proof nameplate placer across all repo wells.
///
/// At `zoom_scale > 1.0`, orbs spread apart in screen space while nameplates remain crisp 1x
/// HUD cards: label budgets unlock smoothly so `+N more` hidden labels materialize, compact
/// mutation labels upgrade to Full, and off-screen orbs never steal slots from visible ones.
pub fn place_global_labels_for_zoom(
    wells: &mut [PlacedRepoWell],
    stage_w: f32,
    canvas_h: f32,
    is_focused: bool,
    zoom_scale: f32,
    cull_viewport: bool,
) {
    let mut obstacles: Vec<Rect> = Vec::new();
    // Reserve the bottom-right zoom HUD pill so nameplates never land behind it.
    obstacles.push(Rect::from_xywh(
        (stage_w - 188.0).max(0.0),
        (canvas_h - 46.0).max(0.0),
        188.0,
        46.0,
    ));
    for w in wells.iter() {
        if w.crest_x + w.crest_w > -12.0
            && w.crest_x < stage_w + 12.0
            && w.crest_y + w.crest_h > -12.0
            && w.crest_y < canvas_h + 12.0
        {
            obstacles.push(Rect::from_xywh(
                w.crest_x - 4.0,
                w.crest_y - 4.0,
                w.crest_w + 8.0,
                w.crest_h + 8.0,
            ));
        }
        for b in &w.beacons {
            if b.x + b.w * 0.5 > -12.0
                && b.x - b.w * 0.5 < stage_w + 12.0
                && b.y + 20.0 > -12.0
                && b.y - 20.0 < canvas_h + 12.0
            {
                obstacles.push(Rect::from_center(b.x, b.y, b.w + 8.0, 32.0));
            }
        }
        for sec in &w.sectors {
            if sec.x + sec.w * 0.5 > -12.0
                && sec.x - sec.w * 0.5 < stage_w + 12.0
                && sec.y + 12.0 > -12.0
                && sec.y - 12.0 < canvas_h + 12.0
            {
                obstacles.push(Rect::from_center(sec.x, sec.y, sec.w + 6.0, 20.0));
            }
        }
    }

    let budgets: Vec<usize> = wells
        .iter()
        .map(|w| well_label_budget_for_zoom(w.radius, w.orbs.len(), is_focused, zoom_scale))
        .collect();
    let mut used_in_well = vec![0usize; wells.len()];

    let mut order: Vec<(usize, usize, f32)> = Vec::new();
    for (wi, w) in wells.iter().enumerate() {
        for (oi, o) in w.orbs.iter().enumerate() {
            order.push((wi, oi, o.priority));
        }
    }
    order.sort_by(|a, b| b.2.total_cmp(&a.2));

    let zoomed_view = cull_viewport || (zoom_scale - 1.0).abs() > 0.01;
    for (wi, oi, _) in order {
        let well_r = wells[wi].radius;
        let well_sparse = wells[wi].orbs.len() <= 8 || zoom_scale >= 1.35;
        let orb = &mut wells[wi].orbs[oi];

        // Skip off-screen orbs when zoomed/panned so visible orbs get every label slot.
        if zoomed_view
            && (orb.cx < -36.0
                || orb.cx > stage_w + 36.0
                || orb.cy < -36.0
                || orb.cy > canvas_h + 36.0)
        {
            orb.label_tier = LabelTier::HoverOnly;
            continue;
        }

        // Default hover position: clear small orbs cleanly so read orbs are never covered
        let default_hw = orb.label_w * 0.5 + 8.0;
        let default_y = if orb.r < 22.0 {
            orb.cy + orb.r + orb.label_h * 0.5 + 4.0
        } else {
            orb.cy + orb.r * 0.78
        };
        orb.label_x = orb
            .cx
            .clamp(default_hw, (stage_w - default_hw).max(default_hw));
        orb.label_y = default_y.clamp(24.0, (canvas_h - 24.0).max(24.0));

        if used_in_well[wi] >= budgets[wi] {
            orb.label_tier = LabelTier::HoverOnly;
            continue;
        }

        let desired_tier = if zoom_scale >= 1.25 && orb.is_mutation {
            LabelTier::Full
        } else if zoom_scale < 0.74 {
            LabelTier::Compact
        } else if orb.label_tier == LabelTier::HoverOnly {
            // Re-evaluate previously hidden orbs when camera zooms in
            if zoom_scale >= 1.35 && orb.is_mutation {
                LabelTier::Full
            } else {
                LabelTier::Compact
            }
        } else {
            orb.label_tier
        };
        let tiers_to_try: &[LabelTier] = match desired_tier {
            LabelTier::Full => &[LabelTier::Full, LabelTier::Compact],
            LabelTier::Compact => &[LabelTier::Compact],
            LabelTier::HoverOnly => &[],
        };

        let mut placed = false;
        for &tier in tiers_to_try {
            let lh = if orb.is_mutation && tier == LabelTier::Full {
                42.0
            } else {
                26.0
            };
            let lw = orb.label_w;
            if let Some((lx, ly, rect)) = find_free_slot(
                orb,
                lw,
                lh,
                well_r,
                well_sparse,
                &obstacles,
                stage_w,
                canvas_h,
            ) {
                orb.label_tier = tier;
                orb.label_x = lx;
                orb.label_y = ly;
                orb.label_h = lh;
                obstacles.push(rect);
                used_in_well[wi] += 1;
                placed = true;
                break;
            }
        }

        if !placed {
            orb.label_tier = LabelTier::HoverOnly;
        }
    }

    for w in wells.iter_mut() {
        w.hidden_labels = w
            .orbs
            .iter()
            .filter(|o| o.label_tier == LabelTier::HoverOnly)
            .count();
    }
}

pub fn well_label_budget(well_radius: f32, orb_count: usize, is_focused: bool) -> usize {
    well_label_budget_for_zoom(well_radius, orb_count, is_focused, 1.0)
}

pub fn well_label_budget_for_zoom(
    well_radius: f32,
    orb_count: usize,
    is_focused: bool,
    zoom_scale: f32,
) -> usize {
    if zoom_scale < 0.85 {
        let overview_cap = if well_radius < 110.0 { 2 } else { 4 };
        return orb_count.min(overview_cap);
    }
    if orb_count <= 8 {
        return orb_count;
    }
    if zoom_scale >= 1.55 {
        return orb_count;
    }
    let area_budget = ((well_radius / 32.0).powi(2) * 0.16).round() as usize;
    let base_cap = if is_focused { 18 } else { 12 };
    let max_cap = if zoom_scale >= 1.0 {
        ((base_cap as f32) * zoom_scale * zoom_scale).round() as usize
    } else {
        ((base_cap as f32) * zoom_scale).round().max(4.0) as usize
    };
    let min_cap = if zoom_scale < 0.75 { 4 } else { 6 };
    area_budget.clamp(min_cap, max_cap).min(orb_count)
}

#[allow(clippy::too_many_arguments)]
fn find_free_slot(
    orb: &PlacedOrb,
    lw: f32,
    lh: f32,
    well_r: f32,
    well_sparse: bool,
    obstacles: &[Rect],
    stage_w: f32,
    canvas_h: f32,
) -> Option<(f32, f32, Rect)> {
    let half_w = lw * 0.5 + 8.0;
    let half_h = lh * 0.5 + 8.0;
    let max_x = (stage_w - half_w).max(half_w);
    let max_y = (canvas_h - half_h).max(half_h);
    let r = orb.r;
    let shift = (well_r * 0.14).clamp(14.0, 28.0);
    let clear_below = orb.cy + r + lh * 0.5 + 4.0;
    let clear_above = orb.cy - r - lh * 0.5 - 4.0;
    let primary_y = if r < 22.0 {
        clear_below
    } else {
        orb.cy + r * 0.78
    };

    let mut candidates = vec![
        (orb.cx, primary_y),
        (orb.cx, clear_below),
        (orb.cx, clear_above),
        (orb.cx + shift, clear_below + 2.0),
        (orb.cx - shift, clear_below + 2.0),
        (orb.cx + r + lw * 0.48 + 4.0, orb.cy),
        (orb.cx - r - lw * 0.48 - 4.0, orb.cy),
        (orb.cx + shift, clear_above - 2.0),
        (orb.cx - shift, clear_above - 2.0),
        (orb.cx, clear_below + 18.0),
        (orb.cx, clear_above - 18.0),
    ];

    if well_sparse {
        candidates.extend_from_slice(&[
            (orb.cx + r + lw * 0.50 + 6.0, clear_below),
            (orb.cx - r - lw * 0.50 - 6.0, clear_below),
            (orb.cx + r + lw * 0.50 + 6.0, clear_above),
            (orb.cx - r - lw * 0.50 - 6.0, clear_above),
            (orb.cx, clear_below + 34.0),
            (orb.cx, clear_above - 34.0),
        ]);
    }

    let max_dx = if well_sparse {
        lw * 0.72 + r + 48.0
    } else {
        lw * 0.58 + r + 34.0
    };
    let max_dy = if well_sparse {
        r + lh + 48.0
    } else {
        r + lh + 32.0
    };

    for (raw_x, raw_y) in candidates {
        let cx = raw_x.clamp(half_w, max_x);
        let cy = raw_y.clamp(half_h, max_y);
        if (cx - orb.cx).abs() > max_dx || (cy - orb.cy).abs() > max_dy {
            continue;
        }
        let rect = Rect::from_center(cx, cy, lw, lh);
        if !obstacles.iter().any(|ob| rect.intersects(*ob, 6.0, 5.0)) {
            return Some((cx, cy, rect));
        }
    }
    None
}
