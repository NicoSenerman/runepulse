use pulse_protocol::{AgentStatus, CloneLink, PulseAction};

use super::super::{AppState, ArchMilestone, MilestoneKind, now_ms};
use super::{StoryFileSpec, TimelineEntrySpec, push_timeline, story_file, story_repo};

impl AppState {
    /// Advances the scripted story scene by one narrative beat (only active in `--scene story`).
    pub fn advance_story_beat(&mut self) -> bool {
        let Some(step) = self.story_step else {
            return false;
        };
        let next = step.saturating_add(1);
        self.story_step = Some(next);
        let now = now_ms();
        let a_web = ("ag:web-1", "web / 2");
        let a_pipe = ("ag:pipe-1", "pipeline / 1");

        match next {
            1 => self.apply_story_beat_1(now, a_web, a_pipe),
            2 => self.apply_story_beat_2(now, a_web, a_pipe),
            3 => self.apply_story_beat_3(now, a_web),
            4 => self.apply_story_beat_4(now, a_web, a_pipe),
            5 => self.apply_story_beat_5(now, a_pipe),
            6 => self.apply_story_beat_6(now, a_pipe),
            7 => self.apply_story_beat_7(now, a_web),
            _ => return false,
        }

        self.tick_epoch = self.tick_epoch.wrapping_add(1);
        true
    }

    fn apply_story_beat_1(&mut self, now: u64, a_web: (&str, &str), a_pipe: (&str, &str)) {
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox.repos = vec![
            story_repo(now, "acme-web", "feat/permissions", 2),
            story_repo(now, "data-pipeline", "main", 1),
        ];
        devbox.files = vec![
            story_file(
                now,
                StoryFileSpec {
                    repo: "acme-web",
                    rel: "src/settings/page.tsx",
                    action: PulseAction::Edit,
                    age_s: 0,
                    touches: 1,
                    add: 24,
                    rem: 6,
                    lines: Some(318),
                    baseline: Some(300),
                    agent: Some(a_web),
                    redacted: false,
                },
            ),
            story_file(
                now,
                StoryFileSpec {
                    repo: "acme-web",
                    rel: "src/billing/page.tsx",
                    action: PulseAction::Create,
                    age_s: 0,
                    touches: 1,
                    add: 94,
                    rem: 0,
                    lines: Some(94),
                    baseline: Some(0),
                    agent: Some(a_web),
                    redacted: false,
                },
            ),
            story_file(
                now,
                StoryFileSpec {
                    repo: "data-pipeline",
                    rel: "src/ingest_worker_v2.py",
                    action: PulseAction::Edit,
                    age_s: 0,
                    touches: 1,
                    add: 32,
                    rem: 4,
                    lines: Some(362),
                    baseline: Some(334),
                    agent: Some(a_pipe),
                    redacted: false,
                },
            ),
            story_file(
                now,
                StoryFileSpec {
                    repo: "data-pipeline",
                    rel: "src/parser.py",
                    action: PulseAction::Read,
                    age_s: 1,
                    touches: 1,
                    add: 0,
                    rem: 0,
                    lines: Some(218),
                    baseline: Some(218),
                    agent: Some(a_pipe),
                    redacted: false,
                },
            ),
        ];
        if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
            ag.active_tool = Some("edit_file".into());
            ag.active_path = Some("/workspace/acme-web/src/settings/page.tsx".into());
            ag.updated_at_ms = now;
        }
        if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
            ag.active_tool = Some("edit_file".into());
            ag.active_path = Some("/workspace/data-pipeline/src/ingest_worker_v2.py".into());
            ag.updated_at_ms = now;
        }
        push_timeline(
            devbox,
            now,
            TimelineEntrySpec {
                agent: a_web,
                action: PulseAction::Edit,
                repo: "acme-web",
                rel: Some("src/settings/page.tsx"),
                exit_code: None,
                summary: "edit_file settings/page.tsx",
            },
        );
        push_timeline(
            devbox,
            now,
            TimelineEntrySpec {
                agent: a_pipe,
                action: PulseAction::Edit,
                repo: "data-pipeline",
                rel: Some("src/ingest_worker_v2.py"),
                exit_code: None,
                summary: "edit_file ingest_worker_v2.py",
            },
        );
    }

    fn apply_story_beat_2(&mut self, now: u64, a_web: (&str, &str), a_pipe: (&str, &str)) {
        let Some(devbox) = self.hosts.get_mut(0) else {
            return;
        };
        devbox.repos = vec![
            story_repo(now, "acme-web", "feat/permissions", 9),
            story_repo(now, "data-pipeline", "main", 2),
        ];
        let extra_web = [
            ("src/lib/permissions.ts", PulseAction::Edit, 2, 34, 8, 386),
            (
                "src/billing/invoice-table.tsx",
                PulseAction::Edit,
                2,
                34,
                8,
                248,
            ),
            (
                "src/billing/stripe-sync.ts",
                PulseAction::Edit,
                2,
                41,
                12,
                312,
            ),
            (
                "src/settings/team-members.tsx",
                PulseAction::Edit,
                2,
                22,
                4,
                196,
            ),
            (
                "src/settings/audit-log.tsx",
                PulseAction::Create,
                1,
                138,
                0,
                138,
            ),
            ("src/lib/policy-cache.ts", PulseAction::Edit, 2, 27, 9, 174),
            ("src/lib/rbac-guards.ts", PulseAction::Edit, 1, 19, 3, 228),
            (
                "src/components/usage-meter.tsx",
                PulseAction::Edit,
                1,
                15,
                2,
                142,
            ),
            ("src/api/roles.ts", PulseAction::Read, 1, 0, 0, 148),
        ];
        for (rel, action, touches, add, rem, lines) in extra_web {
            devbox.files.push(story_file(
                now,
                StoryFileSpec {
                    repo: "acme-web",
                    rel,
                    action,
                    age_s: 0,
                    touches,
                    add,
                    rem,
                    lines: Some(lines),
                    baseline: Some(lines.saturating_sub(add)),
                    agent: Some(a_web),
                    redacted: false,
                },
            ));
        }
        let pipe_extras = [
            (
                "tests/test_ingest.py",
                PulseAction::Edit,
                0,
                2,
                19,
                4,
                Some(312),
                Some(297),
                false,
            ),
            (
                "src/retry.py",
                PulseAction::Read,
                1,
                1,
                0,
                0,
                Some(98),
                Some(98),
                false,
            ),
            (
                ".env.production",
                PulseAction::Read,
                2,
                1,
                0,
                0,
                None,
                None,
                true,
            ),
        ];
        for (rel, action, age_s, touches, add, rem, lines, baseline, redacted) in pipe_extras {
            devbox.files.push(story_file(
                now,
                StoryFileSpec {
                    repo: "data-pipeline",
                    rel,
                    action,
                    age_s,
                    touches,
                    add,
                    rem,
                    lines,
                    baseline,
                    agent: Some(a_pipe),
                    redacted,
                },
            ));
        }
        if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
            ag.active_path = Some("/workspace/acme-web/src/lib/permissions.ts".into());
            ag.mutated_folders = 4;
            ag.updated_at_ms = now;
        }
        push_timeline(
            devbox,
            now,
            TimelineEntrySpec {
                agent: a_web,
                action: PulseAction::Create,
                repo: "acme-web",
                rel: Some("src/settings/audit-log.tsx"),
                exit_code: None,
                summary: "write_file audit-log.tsx (+138L)",
            },
        );
    }

    fn apply_story_beat_3(&mut self, now: u64, a_web: (&str, &str)) {
        let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
        let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
        if let Some(devbox) = self.hosts.get_mut(0) {
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
                f.baseline_line_count = Some(352);
                f.line_count = Some(615);
                f.lines_added = 128;
                f.touch_count = 5;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
                f.signals.escape_delta = 2;
                f.signals.escape_tokens = vec!["as any".into(), "@ts-ignore".into()];
                f.clones = vec![CloneLink {
                    peer_path: p_bill.clone(),
                    shared_lines: 24,
                    line_start: 42,
                    peer_line_start: 18,
                    is_stem_twin: false,
                }];
            }
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
                f.last_touched_ms = now;
                f.clones = vec![CloneLink {
                    peer_path: p_perm.clone(),
                    shared_lines: 24,
                    line_start: 18,
                    peer_line_start: 42,
                    is_stem_twin: false,
                }];
            }
            if let Some(f) = devbox
                .files
                .iter_mut()
                .find(|f| f.rel_path == "src/ingest_worker_v2.py")
            {
                f.baseline_line_count = Some(334);
                f.line_count = Some(586);
                f.lines_added = 264;
                f.touch_count = 3;
                f.recent_mutations_3m = 3;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
            }
            push_timeline(
                devbox,
                now,
                TimelineEntrySpec {
                    agent: a_web,
                    action: PulseAction::Edit,
                    repo: "acme-web",
                    rel: Some("src/lib/permissions.ts"),
                    exit_code: None,
                    summary: "clone detected: permissions.ts ≈ billing/page.tsx (24L)",
                },
            );
        }
        self.milestones.push(ArchMilestone {
            host_id: "devbox".into(),
            path: Some(p_perm),
            kind: MilestoneKind::CloneDetected,
            ts_ms: now,
        });
    }

    fn apply_story_beat_4(&mut self, now: u64, a_web: (&str, &str), a_pipe: (&str, &str)) {
        let p_set = "/workspace/acme-web/src/settings/page.tsx".to_string();
        if let Some(devbox) = self.hosts.get_mut(0) {
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_set) {
                f.baseline_line_count = Some(300);
                f.line_count = Some(512);
                f.lines_added = 218;
                f.touch_count = 4;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
                f.active_mutators = vec![a_web.0.into(), a_pipe.0.into()];
                f.touching_agents = vec![a_web.0.into(), a_pipe.0.into()];
            }
            if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                ag.active_path = Some(p_set.clone());
                ag.updated_at_ms = now;
            }
            push_timeline(
                devbox,
                now,
                TimelineEntrySpec {
                    agent: a_pipe,
                    action: PulseAction::Edit,
                    repo: "acme-web",
                    rel: Some("src/settings/page.tsx"),
                    exit_code: None,
                    summary: "⚡2 contention on settings/page.tsx",
                },
            );
        }
        self.milestones.push(ArchMilestone {
            host_id: "devbox".into(),
            path: Some(p_set),
            kind: MilestoneKind::Contention,
            ts_ms: now,
        });
    }

    fn apply_story_beat_5(&mut self, now: u64, a_pipe: (&str, &str)) {
        let p_ing = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
        let p_tst = "/workspace/data-pipeline/tests/test_ingest.py".to_string();
        if let Some(devbox) = self.hosts.get_mut(0) {
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_ing) {
                f.baseline_line_count = Some(740);
                f.line_count = Some(864);
                f.lines_added = 42;
                f.lines_removed = 11;
                f.touch_count = 6;
                f.recent_mutations_3m = 6;
                f.thrash_score = 88;
                f.signals.oscillating = true;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
            }
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_tst) {
                f.signals.test_skips_added = 1;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
            }
            if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
                ag.status = AgentStatus::Blocked;
                ag.blocked_reason = Some("Oscillating retry loop on ingest_worker_v2.py".into());
                ag.active_tool = Some("bash".into());
                ag.active_path = Some(p_ing.clone());
                ag.last_exit_code = Some(101);
                ag.bash_error_streak = 3;
                ag.updated_at_ms = now;
            }
            push_timeline(
                devbox,
                now,
                TimelineEntrySpec {
                    agent: a_pipe,
                    action: PulseAction::BashError,
                    repo: "data-pipeline",
                    rel: Some("src/ingest_worker_v2.py"),
                    exit_code: Some(101),
                    summary: "pytest tests/test_ingest.py (exit 101 · ↺ revert loop)",
                },
            );
        }
        self.milestones.push(ArchMilestone {
            host_id: "devbox".into(),
            path: Some(p_ing),
            kind: MilestoneKind::ThrashLoop,
            ts_ms: now,
        });
        self.milestones.push(ArchMilestone {
            host_id: "devbox".into(),
            path: Some(p_tst),
            kind: MilestoneKind::TestSabotage,
            ts_ms: now,
        });
    }

    fn apply_story_beat_6(&mut self, now: u64, a_pipe: (&str, &str)) {
        let p_ing = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
        let p_tst = "/workspace/data-pipeline/tests/test_ingest.py".to_string();
        if let Some(devbox) = self.hosts.get_mut(0) {
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_ing) {
                f.baseline_line_count = Some(864);
                f.line_count = Some(378);
                f.lines_added = 18;
                f.lines_removed = 504;
                f.recent_mutations_3m = 1;
                f.thrash_score = 0;
                f.signals.oscillating = false;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
            }
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_tst) {
                f.signals.test_skips_added = 0;
                f.last_touched_ms = now;
                f.last_mutated_ms = Some(now);
            }
            devbox.files.push(story_file(
                now,
                StoryFileSpec {
                    repo: "data-pipeline",
                    rel: "src/retry_backoff.py",
                    action: PulseAction::Create,
                    age_s: 0,
                    touches: 1,
                    add: 148,
                    rem: 0,
                    lines: Some(148),
                    baseline: Some(0),
                    agent: Some(a_pipe),
                    redacted: false,
                },
            ));
            if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_pipe.0) {
                ag.status = AgentStatus::Working;
                ag.blocked_reason = None;
                ag.active_tool = Some("write_file".into());
                ag.active_path = Some("/workspace/data-pipeline/src/retry_backoff.py".into());
                ag.last_exit_code = Some(0);
                ag.bash_error_streak = 0;
                ag.output_tail = Some("pytest: 28 passed (28)".into());
                ag.updated_at_ms = now;
            }
            push_timeline(
                devbox,
                now,
                TimelineEntrySpec {
                    agent: a_pipe,
                    action: PulseAction::Create,
                    repo: "data-pipeline",
                    rel: Some("src/retry_backoff.py"),
                    exit_code: Some(0),
                    summary: "extracted retry_backoff.py · pytest 28 passed",
                },
            );
        }
    }

    fn apply_story_beat_7(&mut self, now: u64, a_web: (&str, &str)) {
        let p_set = "/workspace/acme-web/src/settings/page.tsx".to_string();
        let p_perm = "/workspace/acme-web/src/lib/permissions.ts".to_string();
        let p_bill = "/workspace/acme-web/src/billing/page.tsx".to_string();
        if let Some(devbox) = self.hosts.get_mut(0) {
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_set) {
                f.active_mutators = vec![a_web.0.into()];
                f.touching_agents = vec![a_web.0.into()];
                f.baseline_line_count = Some(512);
                f.line_count = Some(364);
                f.last_touched_ms = now;
            }
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_perm) {
                f.clones.clear();
                f.signals.escape_delta = 0;
                f.signals.escape_tokens.clear();
                f.baseline_line_count = Some(615);
                f.line_count = Some(372);
                f.last_touched_ms = now;
            }
            if let Some(f) = devbox.files.iter_mut().find(|f| f.path == p_bill) {
                f.clones.clear();
                f.last_touched_ms = now;
            }
            devbox.files.push(story_file(
                now,
                StoryFileSpec {
                    repo: "acme-web",
                    rel: "src/lib/grants.ts",
                    action: PulseAction::Create,
                    age_s: 0,
                    touches: 1,
                    add: 92,
                    rem: 0,
                    lines: Some(92),
                    baseline: Some(0),
                    agent: Some(a_web),
                    redacted: false,
                },
            ));
            if let Some(ag) = devbox.agents.iter_mut().find(|a| a.id == a_web.0) {
                ag.active_path = Some("/workspace/acme-web/src/lib/grants.ts".into());
                ag.updated_at_ms = now;
            }
            push_timeline(
                devbox,
                now,
                TimelineEntrySpec {
                    agent: a_web,
                    action: PulseAction::Create,
                    repo: "acme-web",
                    rel: Some("src/lib/grants.ts"),
                    exit_code: Some(0),
                    summary: "deduplicated into src/lib/grants.ts · vitest 42 passed",
                },
            );
        }
    }
}
