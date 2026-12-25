use std::collections::HashMap;

use pulse_protocol::{FileNode, PulseAction};

use super::super::chrome::{ChromeResolveOpts, CrestMode, resolve_well_chrome};
use super::{AgentPackInput, LabelTier, PlacedOrb, RepoPackInput, layout_orbital_stage};

fn dummy_file(repo: &str, idx: usize, lines: u32) -> FileNode {
    let root = format!("/tmp/{repo}");
    let name = format!("module_{idx}.rs");
    FileNode {
        path: format!("{root}/src/{name}"),
        repo_root: root,
        rel_path: format!("src/{name}"),
        folder: "src".into(),
        filename: name,
        last_action: PulseAction::Edit,
        last_agent_id: None,
        last_agent_label: None,
        touching_agents: vec![],
        git_status: Some("M".into()),
        lines_added: 12,
        lines_removed: 3,
        redacted: false,
        deleted: false,
        first_seen_ms: 1000,
        last_touched_ms: 10_000 - (idx as u64 * 100),
        last_mutated_ms: Some(10_000 - (idx as u64 * 100)),
        touch_count: if idx < 3 { 5 } else { 1 },
        last_line: None,
        line_count: Some(lines),
        baseline_line_count: Some(lines.saturating_sub(20)),
        recent_mutations_3m: if idx < 3 { 4 } else { 1 },
        thrash_score: if idx == 2 { 65 } else { 0 },
        active_mutators: vec![],
        clones: vec![],
        signals: Default::default(),
    }
}

#[test]
fn portrait_stacks_three_repos_vertically_without_clipping() {
    let f1 = [dummy_file("alpha", 1, 520), dummy_file("alpha", 2, 180)];
    let f2 = [dummy_file("beta", 1, 900), dummy_file("beta", 2, 220)];
    let f3 = [dummy_file("gamma", 1, 140)];
    let m1: Vec<&FileNode> = f1.iter().collect();
    let m2: Vec<&FileNode> = f2.iter().collect();
    let m3: Vec<&FileNode> = f3.iter().collect();
    let inputs = vec![
        RepoPackInput {
            root: "/tmp/alpha",
            repo_name: "alpha",
            branch: Some("main"),
            bloated_count: 1,
            has_bulk: false,
            mutations: &m1,
            reads: &[],
            agents: vec![],
        },
        RepoPackInput {
            root: "/tmp/beta",
            repo_name: "beta",
            branch: Some("main"),
            bloated_count: 1,
            has_bulk: false,
            mutations: &m2,
            reads: &[],
            agents: vec![],
        },
        RepoPackInput {
            root: "/tmp/gamma",
            repo_name: "gamma",
            branch: Some("main"),
            bloated_count: 0,
            has_bulk: false,
            mutations: &m3,
            reads: &[],
            agents: vec![],
        },
    ];
    let names = HashMap::new();
    let (wells, _h) = layout_orbital_stage(&inputs, &names, 900.0, 1500.0, false, 12_000);
    assert_eq!(wells.len(), 3);
    assert!(wells[1].cy > wells[0].cy + wells[0].radius);
    assert!(wells[2].cy > wells[1].cy + wells[1].radius);
    for w in &wells {
        assert!(
            w.cx - w.radius >= 0.0,
            "well clipped left: {}",
            w.cx - w.radius
        );
        assert!(
            w.cx + w.radius <= 900.0,
            "well clipped right: {}",
            w.cx + w.radius
        );
    }
}

#[test]
fn dense_burst_has_zero_overlapping_persistent_labels_and_keeps_monoliths() {
    let mut files = Vec::new();
    for i in 0..32 {
        let lc = if i == 0 {
            1500
        } else if i == 1 {
            920
        } else if i < 5 {
            460
        } else {
            120
        };
        files.push(dummy_file("runepulse", i, lc));
    }
    let muts: Vec<&FileNode> = files.iter().collect();
    let inputs = vec![RepoPackInput {
        root: "/tmp/runepulse",
        repo_name: "runepulse",
        branch: Some("main"),
        bloated_count: 5,
        has_bulk: false,
        mutations: &muts,
        reads: &[],
        agents: vec![],
    }];
    let names = HashMap::new();
    let (wells, _) = layout_orbital_stage(&inputs, &names, 900.0, 1500.0, false, 12_000);
    let w = &wells[0];
    let visible: Vec<&PlacedOrb> = w
        .orbs
        .iter()
        .filter(|o| o.label_tier != LabelTier::HoverOnly)
        .collect();
    assert!(visible.len() >= 6 && visible.len() <= 14);
    assert!(w.hidden_labels > 0);
    assert!(visible.iter().any(|o| o.path.ends_with("module_0.rs")));
    for i in 0..visible.len() {
        for j in (i + 1)..visible.len() {
            let a = visible[i];
            let b = visible[j];
            let overlap_x = (a.label_x - b.label_x).abs() < (a.label_w + b.label_w) * 0.5;
            let overlap_y = (a.label_y - b.label_y).abs() < (a.label_h + b.label_h) * 0.5;
            assert!(
                !(overlap_x && overlap_y),
                "overlapping labels: {} vs {}",
                a.path,
                b.path
            );
        }
    }

    for i in 0..w.orbs.len() {
        for j in (i + 1)..w.orbs.len() {
            let a = &w.orbs[i];
            let b = &w.orbs[j];
            let dist = (a.cx - b.cx).hypot(a.cy - b.cy);
            assert!(
                dist >= a.r + b.r - 1.5,
                "overlapping orbs in dense 32-file well: {} vs {} (dist={dist:.1}, sum_r={:.1})",
                a.path,
                b.path,
                a.r + b.r
            );
        }
    }
    let min_ox = w.orbs.iter().map(|o| o.cx - o.r).fold(f32::MAX, f32::min);
    let max_ox = w.orbs.iter().map(|o| o.cx + o.r).fold(f32::MIN, f32::max);
    let min_oy = w.orbs.iter().map(|o| o.cy - o.r).fold(f32::MAX, f32::min);
    let max_oy = w.orbs.iter().map(|o| o.cy + o.r).fold(f32::MIN, f32::max);
    let aspect = (max_ox - min_ox) / (max_oy - min_oy).max(1.0);
    assert!(
        (0.62..=1.60).contains(&aspect),
        "expected balanced circular packing in dense well, got aspect={aspect:.2}"
    );
}

#[test]
fn ten_repos_on_widescreen_use_full_width_with_zero_crest_or_beacon_overlaps() {
    let mut owned: Vec<(String, Vec<FileNode>)> = Vec::new();
    for r in 0..10 {
        let name = format!("repo-service-{r}");
        let count = if r < 2 { 10 } else { 2 };
        let files: Vec<FileNode> = (0..count)
            .map(|i| dummy_file(&name, i, if i == 0 { 900 } else { 220 }))
            .collect();
        owned.push((name, files));
    }
    let mut_slices: Vec<Vec<&FileNode>> = owned.iter().map(|(_, fs)| fs.iter().collect()).collect();
    let inputs: Vec<RepoPackInput<'_>> = owned
        .iter()
        .enumerate()
        .map(|(r, (name, _))| RepoPackInput {
            root: &mut_slices[r][0].repo_root,
            repo_name: name.as_str(),
            branch: Some("main"),
            bloated_count: 1,
            has_bulk: false,
            mutations: &mut_slices[r],
            reads: &[],
            agents: if r < 3 {
                vec![
                    AgentPackInput {
                        id: format!("ag-{r}-a"),
                        full_w: 190.0,
                        compact_w: 120.0,
                        blocked: r == 0,
                    },
                    AgentPackInput {
                        id: format!("ag-{r}-b"),
                        full_w: 175.0,
                        compact_w: 118.0,
                        blocked: false,
                    },
                ]
            } else {
                vec![]
            },
        })
        .collect();

    let names = HashMap::new();
    let stage_w = 1920.0;
    let stage_h = 960.0;
    let (mut wells, canvas_h) =
        layout_orbital_stage(&inputs, &names, stage_w, stage_h, false, 12_000);
    assert_eq!(wells.len(), 10);

    let min_x = wells
        .iter()
        .map(|w| w.cx - w.radius)
        .fold(f32::MAX, f32::min);
    let max_x = wells
        .iter()
        .map(|w| w.cx + w.radius)
        .fold(f32::MIN, f32::max);
    assert!(
        (max_x - min_x) > stage_w * 0.68,
        "expected widescreen spread, got {:.1}px of {:.1}px",
        max_x - min_x,
        stage_w
    );

    for i in 0..wells.len() {
        for j in (i + 1)..wells.len() {
            let a = &wells[i];
            let b = &wells[j];
            let dist = (a.cx - b.cx).hypot(a.cy - b.cy);
            assert!(
                dist >= a.radius + b.radius - 1.0,
                "overlapping membranes: {} vs {} (dist={:.1}, sum_r={:.1})",
                a.repo_name,
                b.repo_name,
                dist,
                a.radius + b.radius
            );
        }
    }

    for i in 0..wells.len() {
        for j in (i + 1)..wells.len() {
            let a = &wells[i];
            let b = &wells[j];
            let ox = a.crest_x < b.crest_x + b.crest_w && a.crest_x + a.crest_w > b.crest_x;
            let oy = a.crest_y < b.crest_y + b.crest_h && a.crest_y + a.crest_h > b.crest_y;
            assert!(
                !(ox && oy),
                "overlapping crests at 100%: {} vs {}",
                a.repo_name,
                b.repo_name
            );
        }
    }

    for w in &mut wells {
        w.cx = (w.cx - stage_w * 0.5) * 0.70 + stage_w * 0.5;
        w.cy = (w.cy - stage_h * 0.5) * 0.70 + stage_h * 0.5;
        w.radius *= 0.70;
    }
    resolve_well_chrome(
        &mut wells,
        ChromeResolveOpts {
            stage_w,
            canvas_h,
            zoom_scale: 0.70,
            cull_viewport: true,
            allow_top_crest_pin: false,
            in_all_zone: false,
            has_tidy: &[],
        },
    );

    assert!(wells.iter().all(|w| w.crest_mode == CrestMode::Overview));
    assert_eq!(wells[0].beacons.len(), 1);
    assert_eq!(wells[0].beacons[0].extra_agent_ids.len(), 1);
    assert!(wells[0].beacons[0].w >= 150.0);
    for i in 0..wells.len() {
        for j in (i + 1)..wells.len() {
            let a = &wells[i];
            let b = &wells[j];
            let ox = a.crest_x < b.crest_x + b.crest_w && a.crest_x + a.crest_w > b.crest_x;
            let oy = a.crest_y < b.crest_y + b.crest_h && a.crest_y + a.crest_h > b.crest_y;
            assert!(
                !(ox && oy),
                "overlapping crests at 70%: {} vs {}",
                a.repo_name,
                b.repo_name
            );
        }
    }
}
