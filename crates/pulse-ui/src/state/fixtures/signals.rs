use pulse_protocol::{CloneLink, PulseAction};

use super::super::{AppState, ArchMilestone, MilestoneKind, now_ms};
use super::{DemoFileSpec, mk_file};

impl AppState {
    /// Showcases architectural signals: threshold crossing, oscillating thrash loop,
    /// multi-agent contention (`⚡2`), violet harmonic clone chord, test sabotage, escape hatches, and Away Spotlight.
    pub fn seed_signals_fixture(&mut self) {
        self.seed_demo_fixture();
        let now = now_ms();
        self.last_interaction_ms = now.saturating_sub(14 * 60 * 1000);
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox
            .bulk_notices
            .insert("/workspace/acme-web".into(), (28, now - 4_000));
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "src/settings/page.tsx")
        {
            f.baseline_line_count = Some(360);
            f.line_count = Some(512);
            f.active_mutators = vec!["ag:web-1".into(), "ag:pipe-1".into()];
            f.touching_agents = vec!["ag:web-1".into(), "ag:pipe-1".into()];
        }
        let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
        let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
        if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
            f.clones.push(CloneLink {
                peer_path: p_bill.clone(),
                shared_lines: 24,
                line_start: 42,
                peer_line_start: 18,
                is_stem_twin: false,
            });
            f.signals.escape_delta = 2;
            f.signals.escape_tokens = vec!["as any".into(), "@ts-ignore".into()];
        }
        if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
            f.clones.push(CloneLink {
                peer_path: p_perm.clone(),
                shared_lines: 24,
                line_start: 18,
                peer_line_start: 42,
                is_stem_twin: false,
            });
        }
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "src/ingest_worker_v2.py")
        {
            f.baseline_line_count = Some(740);
            f.line_count = Some(864);
            f.recent_mutations_3m = 6;
            f.thrash_score = 88;
            f.signals.oscillating = true;
        }
        if let Some(f) = devbox
            .files
            .iter_mut()
            .find(|f| f.rel_path == "tests/test_ingest.py")
        {
            f.signals.test_skips_added = 1;
        }
        self.milestones = vec![
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/acme-web/src/settings/page.tsx".into()),
                kind: MilestoneKind::Contention,
                ts_ms: now - 30_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/data-pipeline/src/ingest_worker_v2.py".into()),
                kind: MilestoneKind::ThrashLoop,
                ts_ms: now - 45_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some("/workspace/data-pipeline/tests/test_ingest.py".into()),
                kind: MilestoneKind::TestSabotage,
                ts_ms: now - 50_000,
            },
            ArchMilestone {
                host_id: "devbox".into(),
                path: Some(p_perm),
                kind: MilestoneKind::CloneDetected,
                ts_ms: now - 60_000,
            },
        ];
    }

    /// Rich showcase fixture for `--demo` & video capture: combines all architectural signals
    /// with extra files in `acme-web` so zooming in visibly blooms clusters & unmasks hidden labels.
    pub fn seed_showcase_fixture(&mut self) {
        self.seed_signals_fixture();
        let now = now_ms();
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        let a1 = Some(("ag:web-1", "web / 2"));
        let extras = [
            (
                "src/billing/invoice-table.tsx",
                PulseAction::Edit,
                16,
                2,
                34,
                8,
                Some(248),
            ),
            (
                "src/billing/stripe-sync.ts",
                PulseAction::Edit,
                24,
                3,
                41,
                12,
                Some(312),
            ),
            (
                "src/settings/team-members.tsx",
                PulseAction::Edit,
                31,
                2,
                22,
                4,
                Some(196),
            ),
            (
                "src/settings/audit-log.tsx",
                PulseAction::Create,
                45,
                1,
                138,
                0,
                Some(138),
            ),
            (
                "src/lib/policy-cache.ts",
                PulseAction::Edit,
                52,
                2,
                27,
                9,
                Some(174),
            ),
            (
                "src/lib/rbac-guards.ts",
                PulseAction::Edit,
                64,
                1,
                19,
                3,
                Some(228),
            ),
            (
                "src/components/usage-meter.tsx",
                PulseAction::Edit,
                88,
                1,
                15,
                2,
                Some(142),
            ),
        ];
        for (rel, action, age_s, touches, add, rem, lines) in extras {
            devbox.files.push(mk_file(
                now,
                DemoFileSpec {
                    repo: "acme-web",
                    rel,
                    action,
                    age_s,
                    touches,
                    add,
                    rem,
                    lines,
                    agent: a1,
                    redacted: false,
                },
            ));
        }
    }
}
