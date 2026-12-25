use pulse_protocol::{
    DiffBase, FileInspectResponse, FileNode, FileSignals, LineTouch, PulseAction, TreeEntry,
    TreeResponse,
};

use crate::format::{file_matched_id, repo_matched_id};

use super::super::{
    AppState, EXPLORER_ROOT_DEPTH, FileInspectorState, FolderInspectorState, InspectorState, now_ms,
};

impl AppState {
    pub fn open_demo_diff_inspector(&mut self) {
        self.seed_demo_fixture();
        let path = "/workspace/data-pipeline/src/ingest_worker_v2.py".to_string();
        let mut fi = FileInspectorState::new(
            "devbox".to_string(),
            path.clone(),
            file_matched_id("devbox", &path),
            true,
        );
        let patch = concat!(
            "--- a/src/ingest_worker_v2.py\n",
            "+++ b/src/ingest_worker_v2.py\n",
            "@@ -138,7 +138,10 @@ def fetch_batch(session, batch_id: int) -> dict:\n",
            "     headers = build_headers(session)\n",
            "-    resp = session.get(url, timeout=15)\n",
            "-    return resp.json()\n",
            "+    for attempt in range(3):\n",
            "+        resp = session.get(url, headers=headers, timeout=20)\n",
            "+        if resp.status_code == 200:\n",
            "+            return resp.json()\n",
            "+    raise FetchBlockedError(f\"status={resp.status_code}\")\n",
        );
        fi.apply_response(
            FileInspectResponse {
                host: "devbox".into(),
                path,
                repo_root: Some("/workspace/data-pipeline".into()),
                rel_path: Some("src/ingest_worker_v2.py".into()),
                language: Some("python".into()),
                diff_base: DiffBase::Session,
                has_preexisting_dirty: true,
                redacted: false,
                deleted: false,
                binary: false,
                truncated: false,
                size_bytes: 1240,
                content: Some(
                    "def fetch_batch(session, batch_id: int) -> dict:\n    headers = build_headers(session)\n    for attempt in range(3):\n        resp = session.get(url, headers=headers, timeout=20)\n        if resp.status_code == 200:\n            return resp.json()\n    raise FetchBlockedError(f\"status={resp.status_code}\")\n"
                        .into(),
                ),
                unified_diff: Some(patch.into()),
                lines_added: 5,
                lines_removed: 2,
                touches: vec![LineTouch {
                    line_start: 141,
                    line_end: 145,
                    agent_id: "ag:pipe-1".into(),
                    agent_label: "pipeline / 1".into(),
                    action: PulseAction::Edit,
                    ts_ms: now_ms() - 2_000,
                }],
            },
            true,
        );
        self.inspector = Some(InspectorState::File(Box::new(fi)));
    }

    pub fn open_demo_folder_inspector(&mut self) {
        self.seed_demo_fixture();
        let root = "/workspace/data-pipeline".to_string();
        let files = self.hosts[0].files.clone();
        let mut folder = FolderInspectorState::new(
            "devbox".into(),
            root.clone(),
            repo_matched_id("devbox", &root),
            1,
        );
        folder.apply_tree(
            build_demo_tree_response("devbox", &root, &files),
            EXPLORER_ROOT_DEPTH,
            &files,
        );
        self.inspector = Some(InspectorState::Folder(Box::new(folder)));
        self.auto_select_folder_file(None);
    }
}

/// Synthesizes a realistic `FileInspectResponse` for offline `--demo` & headless showcase runs.
pub fn build_demo_file_inspect_response(
    host_id: &str,
    path: &str,
    file: Option<&FileNode>,
) -> FileInspectResponse {
    let now = now_ms();
    let rel = file
        .map(|f| f.rel_path.clone())
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string());
    let repo_root = file.map(|f| f.repo_root.clone());
    let redacted = file.is_some_and(|f| f.redacted);
    let deleted = file.is_some_and(|f| f.deleted);

    if redacted {
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: None,
            diff_base: DiffBase::Session,
            has_preexisting_dirty: false,
            redacted: true,
            deleted: false,
            binary: false,
            truncated: false,
            size_bytes: 0,
            content: None,
            unified_diff: None,
            lines_added: 0,
            lines_removed: 0,
            touches: Vec::new(),
        };
    }

    if rel.ends_with("ingest_worker_v2.py") {
        let patch = concat!(
            "--- a/src/ingest_worker_v2.py\n",
            "+++ b/src/ingest_worker_v2.py\n",
            "@@ -136,12 +136,19 @@ def fetch_batch(session, batch_id: int) -> dict:\n",
            "     headers = build_headers(session)\n",
            "     url = f\"{BASE_URL}/v2/batches/{batch_id}\"\n",
            "-    resp = session.get(url, headers=headers, timeout=15)\n",
            "-    if resp.status_code != 200:\n",
            "-        raise FetchError(resp.status_code)\n",
            "-    return resp.json()\n",
            "+    last_status = 0\n",
            "+    for attempt in range(4):\n",
            "+        resp = session.get(url, headers=headers, timeout=20)\n",
            "+        last_status = resp.status_code\n",
            "+        if last_status == 200:\n",
            "+            return parse_payload(resp.json(), batch_id)\n",
            "+        if last_status == 429:\n",
            "+            backoff_sleep(attempt, jitter=True)\n",
            "+            continue\n",
            "+        break\n",
            "+    raise FetchBlockedError(f\"batch={batch_id} status={last_status}\")\n",
            "@@ -412,6 +419,14 @@ def parse_payload(raw: dict, batch_id: int) -> dict:\n",
            "     records = raw.get(\"items\", [])\n",
            "+    # Guard against partial page truncation from upstream cursor reset\n",
            "+    if not records and raw.get(\"next_cursor\"):\n",
            "+        metrics.inc(\"ingest.empty_cursor_page\", batch=batch_id)\n",
            "+        return {\"items\": [], \"cursor\": raw[\"next_cursor\"]}\n",
            "+    deduped = {r[\"id\"]: normalize_record(r) for r in records if r.get(\"id\")}\n",
            "+    return {\"items\": list(deduped.values()), \"cursor\": raw.get(\"next_cursor\")}\n",
        );
        let content = concat!(
            "\"\"\"Streaming batch ingestion worker (864L monolith — candidate for split).\"\"\"\n",
            "from __future__ import annotations\n\n",
            "import time\n",
            "from typing import Any\n\n",
            "BASE_URL = \"https://api.internal.example\"\n\n",
            "def fetch_batch(session, batch_id: int) -> dict[str, Any]:\n",
            "    headers = build_headers(session)\n",
            "    url = f\"{BASE_URL}/v2/batches/{batch_id}\"\n",
            "    last_status = 0\n",
            "    for attempt in range(4):\n",
            "        resp = session.get(url, headers=headers, timeout=20)\n",
            "        last_status = resp.status_code\n",
            "        if last_status == 200:\n",
            "            return parse_payload(resp.json(), batch_id)\n",
            "        if last_status == 429:\n",
            "            backoff_sleep(attempt, jitter=True)\n",
            "            continue\n",
            "        break\n",
            "    raise FetchBlockedError(f\"batch={batch_id} status={last_status}\")\n",
        );
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: Some("python".into()),
            diff_base: DiffBase::Session,
            has_preexisting_dirty: true,
            redacted: false,
            deleted,
            binary: false,
            truncated: false,
            size_bytes: 28_420,
            content: Some(format!(
                "{content}{}",
                "\n# ... (remaining pipeline stages)\n".repeat(421)
            )),
            unified_diff: Some(patch.into()),
            lines_added: 42,
            lines_removed: 11,
            touches: vec![LineTouch {
                line_start: 140,
                line_end: 150,
                agent_id: "ag:pipe-1".into(),
                agent_label: "pipeline / 1".into(),
                action: PulseAction::Edit,
                ts_ms: now.saturating_sub(2_000),
            }],
        };
    }

    if rel.ends_with("permissions.ts") || rel.ends_with("billing/page.tsx") {
        let patch = format!(
            "--- a/{rel}\n\
             +++ b/{rel}\n\
             @@ -38,9 +38,17 @@ export function resolveGrantScope(user: SessionUser, orgId: string) {{\n\
             -  return user.grants.filter((g) => g.orgId === orgId);\n\
             +  // @ts-ignore — temporary bypass while migrating role union\n\
             +  const raw = (user as any).effectiveGrants ?? user.grants;\n\
             +  const scoped = raw.filter((g: Grant) => g.orgId === orgId && !g.revokedAt);\n\
             +  return scoped.sort((a: Grant, b: Grant) => a.priority - b.priority);\n\
              }}\n"
        );
        return FileInspectResponse {
            host: host_id.into(),
            path: path.into(),
            repo_root,
            rel_path: Some(rel),
            language: Some("typescript".into()),
            diff_base: DiffBase::Session,
            has_preexisting_dirty: false,
            redacted: false,
            deleted,
            binary: false,
            truncated: false,
            size_bytes: 14_820,
            content: Some(
                "export function resolveGrantScope(user: SessionUser, orgId: string) {\n  // @ts-ignore — temporary bypass while migrating role union\n  const raw = (user as any).effectiveGrants ?? user.grants;\n  return raw.filter((g: Grant) => g.orgId === orgId && !g.revokedAt);\n}\n"
                    .into(),
            ),
            unified_diff: Some(patch),
            lines_added: file.map_or(12, |f| f.lines_added),
            lines_removed: file.map_or(4, |f| f.lines_removed),
            touches: vec![LineTouch {
                line_start: 39,
                line_end: 43,
                agent_id: "ag:web-1".into(),
                agent_label: "web / 2".into(),
                action: PulseAction::Edit,
                ts_ms: now.saturating_sub(8_000),
            }],
        };
    }

    let lang = if rel.ends_with(".py") {
        Some("python".into())
    } else if rel.ends_with(".ts") || rel.ends_with(".tsx") {
        Some("typescript".into())
    } else if rel.ends_with(".rs") {
        Some("rust".into())
    } else {
        None
    };
    let patch = format!(
        "--- a/{rel}\n\
         +++ b/{rel}\n\
         @@ -12,4 +12,9 @@\n\
         -  // previous implementation\n\
         +  // updated during active agent session\n\
         +  assert_invariant(ctx);\n"
    );
    FileInspectResponse {
        host: host_id.into(),
        path: path.into(),
        repo_root,
        rel_path: Some(rel),
        language: lang,
        diff_base: DiffBase::Session,
        has_preexisting_dirty: false,
        redacted: false,
        deleted,
        binary: false,
        truncated: false,
        size_bytes: 4_200,
        content: Some("// Demo preview content\n".into()),
        unified_diff: Some(patch),
        lines_added: file.map_or(6, |f| f.lines_added),
        lines_removed: file.map_or(2, |f| f.lines_removed),
        touches: Vec::new(),
    }
}

pub fn build_demo_tree_response(host_id: &str, root: &str, files: &[FileNode]) -> TreeResponse {
    let mut entries = Vec::new();
    let mut seen_dirs = std::collections::BTreeSet::new();
    for f in files.iter().filter(|f| f.repo_root == root) {
        if !f.folder.is_empty() {
            let mut acc = String::new();
            for part in f.folder.split('/') {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                if seen_dirs.insert(acc.clone()) {
                    entries.push(TreeEntry {
                        path: format!("{root}/{acc}"),
                        rel_path: acc.clone(),
                        name: part.into(),
                        is_dir: true,
                        git_status: None,
                        lines_added: 0,
                        lines_removed: 0,
                        last_touched_ms: None,
                        last_action: None,
                        redacted: false,
                        has_children: true,
                        line_count: None,
                        baseline_line_count: None,
                        clone_count: 0,
                        signals: FileSignals::default(),
                    });
                }
            }
        }
        entries.push(TreeEntry {
            path: f.path.clone(),
            rel_path: f.rel_path.clone(),
            name: f.filename.clone(),
            is_dir: false,
            git_status: Some(match f.last_action {
                PulseAction::Create => "A".into(),
                PulseAction::Delete => "D".into(),
                _ => "M".into(),
            }),
            lines_added: f.lines_added,
            lines_removed: f.lines_removed,
            last_touched_ms: Some(f.last_touched_ms),
            last_action: Some(f.last_action),
            redacted: f.redacted,
            has_children: false,
            line_count: f.line_count,
            baseline_line_count: f.baseline_line_count,
            clone_count: f.clones.len() as u16,
            signals: f.signals.clone(),
        });
    }
    TreeResponse {
        host: host_id.into(),
        root: root.into(),
        entries,
        truncated: false,
    }
}
