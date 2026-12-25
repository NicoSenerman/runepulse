use crate::format::middle_truncate;

use super::super::chrome::{
    ChromeResolveOpts, CrestSizeSpec, choose_crest_mode, estimate_crest_size, resolve_well_chrome,
};
use super::super::labels::well_label_budget;
use super::{
    LocalSector, LocalWell, PlacedAgentBeacon, PlacedOrb, PlacedRepoWell, PlacedSector,
    WellFootprint, well_footprint,
};

pub(super) fn auto_frame_wells(
    local_wells: Vec<LocalWell>,
    well_centers: &[(f32, f32)],
    stage_w: f32,
    stage_h: f32,
    is_focused: bool,
    prefer_vertical_scroll: bool,
) -> (Vec<PlacedRepoWell>, f32) {
    let fps: Vec<WellFootprint> = local_wells
        .iter()
        .map(|w| well_footprint(w, stage_w))
        .collect();

    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for (fp, &(cx, cy)) in fps.iter().zip(well_centers.iter()) {
        min_x = min_x.min(cx - fp.half_w);
        max_x = max_x.max(cx + fp.half_w);
        min_y = min_y.min(cy - fp.top_h);
        max_y = max_y.max(cy + fp.bot_h);
    }

    let raw_w = (max_x - min_x).max(200.0);
    let raw_h = (max_y - min_y).max(200.0);
    let avail_w = (stage_w - 32.0).max(300.0);
    let avail_h = (stage_h - 44.0).max(280.0);

    let fit_w = avail_w / raw_w;
    let fit_h = avail_h / raw_h;
    let scale = if prefer_vertical_scroll {
        fit_w.clamp(0.65, 1.04)
    } else if fit_w.min(fit_h) >= 0.78 {
        fit_w.min(fit_h).clamp(0.78, 1.12)
    } else {
        fit_w.clamp(0.65, 1.06)
    };

    let scaled_w = raw_w * scale;
    let scaled_h = raw_h * scale;
    let canvas_h = stage_h.max(scaled_h + 48.0);
    let offset_x = (stage_w - scaled_w) * 0.5 - min_x * scale;
    let offset_y = if scaled_h + 48.0 > stage_h {
        24.0 - min_y * scale
    } else {
        (canvas_h - scaled_h) * 0.5 - min_y * scale
    };

    let mut pending_sectors: Vec<Vec<LocalSector>> = Vec::with_capacity(local_wells.len());
    let mut placed_wells = Vec::with_capacity(local_wells.len());
    for (lw, &(lcx, lcy)) in local_wells.into_iter().zip(well_centers.iter()) {
        let wcx = lcx * scale + offset_x;
        let wcy = lcy * scale + offset_y;
        let wr = lw.radius * scale;

        let orbs: Vec<PlacedOrb> = lw
            .orbs
            .into_iter()
            .map(|mut o| {
                o.cx = wcx + o.cx * scale;
                o.cy = wcy + o.cy * scale;
                o.r = (o.r * scale).max(if o.is_mutation {
                    (12.0 * scale).max(9.5)
                } else {
                    (8.5 * scale).max(7.5)
                });
                o.label_x = o.cx;
                o.label_y = o.cy + o.r * 0.78;
                o
            })
            .collect();

        let est_budget = well_label_budget(wr, orbs.len(), is_focused);
        let est_hidden = orbs.len().saturating_sub(est_budget);
        let mode = choose_crest_mode(wr, lw.compact, 1.0);
        let (crest_w, crest_h) = estimate_crest_size(CrestSizeSpec {
            repo_name: &lw.repo_name,
            branch: lw.branch.as_deref(),
            bloated_count: lw.bloated_count,
            hidden_labels: est_hidden,
            has_bulk: lw.has_bulk,
            has_tidy: false,
            in_all_zone: false,
            well_radius: wr,
            mode,
            stage_w,
        });
        let crest_x = (wcx - crest_w * 0.5).clamp(10.0, (stage_w - crest_w - 10.0).max(10.0));
        let crest_y = (wcy - wr - crest_h - 8.0).max(8.0);

        let beacons: Vec<PlacedAgentBeacon> = lw
            .agents
            .into_iter()
            .map(|ag| {
                let fw = ag.full_w.clamp(120.0, (stage_w - 20.0).max(120.0));
                let cw = ag.compact_w.clamp(98.0, (stage_w - 20.0).max(98.0));
                PlacedAgentBeacon {
                    agent_id: ag.id,
                    extra_agent_ids: Vec::new(),
                    x: wcx,
                    y: wcy,
                    w: fw,
                    full_w: fw,
                    compact_w: cw,
                    blocked: ag.blocked,
                    compact: false,
                }
            })
            .collect();

        pending_sectors.push(lw.sectors);
        placed_wells.push(PlacedRepoWell {
            root: lw.root,
            repo_name: lw.repo_name,
            branch: lw.branch,
            bloated_count: lw.bloated_count,
            has_bulk: lw.has_bulk,
            compact: lw.compact,
            crest_mode: mode,
            cx: wcx,
            cy: wcy,
            radius: wr,
            crest_x,
            crest_y,
            crest_w,
            crest_h,
            hidden_labels: est_hidden,
            orbs,
            beacons,
            sectors: Vec::new(),
        });
    }

    // Globally resolve all repo crests and orbiting agent beacons before placing sector ticks.
    resolve_well_chrome(
        &mut placed_wells,
        ChromeResolveOpts {
            stage_w,
            canvas_h,
            zoom_scale: 1.0,
            cull_viewport: false,
            allow_top_crest_pin: false,
            in_all_zone: false,
            has_tidy: &[],
        },
    );

    place_well_sectors(&mut placed_wells, pending_sectors, stage_w, canvas_h);
    (placed_wells, canvas_h)
}

fn place_well_sectors(
    placed_wells: &mut [PlacedRepoWell],
    pending_sectors: Vec<Vec<LocalSector>>,
    stage_w: f32,
    canvas_h: f32,
) {
    let max_sec_chars = if stage_w < 680.0 { 10 } else { 14 };
    let angular_nudges = [0.0f32, 0.26, -0.26, 0.52, -0.52, 0.78, -0.78];
    for (well, raw_sectors) in placed_wells.iter_mut().zip(pending_sectors) {
        let tick_r = (well.radius - 14.0).max(40.0);
        let min_y = if well.crest_y < well.cy {
            well.crest_y + well.crest_h + 14.0
        } else {
            16.0
        };
        let max_y = (canvas_h - 16.0).max(min_y);
        let mut sectors: Vec<PlacedSector> = Vec::with_capacity(raw_sectors.len());
        for sec in raw_sectors {
            let display = format!(
                "{} · {}",
                middle_truncate(&sec.label, max_sec_chars),
                sec.count
            );
            let tick_w = ((display.chars().count() as f32) * 8.6 + 20.0)
                .clamp(86.0, (stage_w - 20.0).max(86.0));
            let half_w = tick_w * 0.5 + 8.0;

            let mut chosen: Option<(f32, f32)> = None;
            for &delta in &angular_nudges {
                let ang = sec.angle + delta;
                let sx =
                    (well.cx + ang.cos() * tick_r).clamp(half_w, (stage_w - half_w).max(half_w));
                let sy = (well.cy + ang.sin() * tick_r).clamp(min_y, max_y);
                let hits_crest = sx - tick_w * 0.5 < well.crest_x + well.crest_w + 6.0
                    && sx + tick_w * 0.5 > well.crest_x - 6.0
                    && sy - 9.0 < well.crest_y + well.crest_h + 6.0
                    && sy + 9.0 > well.crest_y - 6.0;
                if hits_crest {
                    continue;
                }
                let hits_beacon = well.beacons.iter().any(|b| {
                    sx - tick_w * 0.5 < b.x + b.w * 0.5 + 8.0
                        && sx + tick_w * 0.5 > b.x - b.w * 0.5 - 8.0
                        && sy - 9.0 < b.y + 18.0
                        && sy + 9.0 > b.y - 18.0
                });
                if hits_beacon {
                    continue;
                }
                let hits_sector = sectors.iter().any(|s| {
                    sx - tick_w * 0.5 < s.x + s.w * 0.5 + 14.0
                        && sx + tick_w * 0.5 > s.x - s.w * 0.5 - 14.0
                        && sy - 9.0 < s.y + 14.0
                        && sy + 9.0 > s.y - 14.0
                });
                if !hits_sector {
                    chosen = Some((sx, sy));
                    break;
                }
            }
            if let Some((sx, sy)) = chosen {
                sectors.push(PlacedSector {
                    label: sec.label,
                    display,
                    count: sec.count,
                    x: sx,
                    y: sy,
                    w: tick_w,
                    is_sprawl: sec.is_sprawl,
                });
            }
        }
        well.sectors = sectors;
    }
}
