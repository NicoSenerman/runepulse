use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use pulse_protocol::{
    DiffBase, FileInspectResponse, FileNode, FileSignals, TreeEntry, TreeResponse,
};

use crate::git::{file_head_diff, find_git_root, unified_diff_from_texts};
use crate::noise::{is_fs_ignored_dir_name, is_hard_noise_path};
use crate::security::{count_str_lines, is_secret_path, read_safe_file};
use crate::state::AppState;

pub fn is_ignored_dir_name(name: &str) -> bool {
    is_fs_ignored_dir_name(name)
}

pub fn guess_language(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "py" => "python",
        "go" => "go",
        "json" | "jsonc" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "mdx" => "markdown",
        "sh" | "bash" | "zsh" => "bash",
        "fish" => "fish",
        "sql" => "sql",
        "html" => "html",
        "css" | "scss" => "css",
        "wgsl" => "wgsl",
        "c" | "h" => "c",
        "cc" | "cpp" | "hpp" => "cpp",
        "dockerfile" => "dockerfile",
        _ => return None,
    };
    Some(lang.to_string())
}

pub async fn inspect_file(
    state: &Arc<AppState>,
    raw_path: &str,
    diff_param: Option<&str>,
) -> Result<FileInspectResponse, StatusCode> {
    let valid = state
        .jail
        .validate(raw_path, true)
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let path_str = valid.to_string_lossy().into_owned();
    let repo_root = find_git_root(&valid).map(|p| p.to_string_lossy().into_owned());
    let rel_path = repo_root.as_ref().and_then(|r| {
        valid
            .strip_prefix(r)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    });
    let diff_base = match diff_param {
        Some("session") => DiffBase::Session,
        Some("turn") => DiffBase::Turn,
        _ => DiffBase::Head,
    };

    let (touches, baseline, is_untracked) = state.file_inspect_context(&path_str).await;
    let has_preexisting_dirty = baseline.as_ref().is_some_and(|b| b.has_preexisting_dirty);

    if is_secret_path(&valid) {
        let valid_c = valid.clone();
        let deleted = tokio::task::spawn_blocking(move || !valid_c.exists())
            .await
            .unwrap_or(false);
        return Ok(FileInspectResponse {
            host: state.config.host_name.clone(),
            path: path_str,
            repo_root,
            rel_path,
            language: None,
            diff_base,
            has_preexisting_dirty,
            redacted: true,
            deleted,
            binary: false,
            truncated: false,
            size_bytes: 0,
            content: None,
            unified_diff: None,
            lines_added: 0,
            lines_removed: 0,
            touches,
        });
    }

    let valid_read = valid.clone();
    let max_bytes = state.config.max_file_bytes;
    let (deleted, content, binary, truncated, size_bytes) =
        tokio::task::spawn_blocking(move || -> Result<_, StatusCode> {
            if !valid_read.exists() {
                return Ok((true, None, false, false, 0));
            }
            match read_safe_file(&valid_read, max_bytes) {
                Ok(r) => Ok((false, r.content, r.binary, r.truncated, r.size_bytes)),
                Err(_) => Err(StatusCode::NOT_FOUND),
            }
        })
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;

    // Self-heal daemon FileNode metrics from the exact file contents we just read
    if deleted || (!binary && !truncated) {
        let exact_lines = if deleted {
            None
        } else {
            content.as_deref().map(count_str_lines)
        };
        state
            .reconcile_file_metrics(&path_str, deleted, exact_lines)
            .await;
    }

    let label_rel = rel_path.clone().unwrap_or_else(|| path_str.clone());
    let (unified_diff, lines_added, lines_removed) = match diff_base {
        DiffBase::Head => {
            if let (Some(root), Some(rel)) = (&repo_root, &rel_path) {
                if let Some((d, a, r)) = file_head_diff(Path::new(root), rel).await {
                    (Some(d), a, r)
                } else if is_untracked {
                    if let Some(text) = content.clone() {
                        let lbl = label_rel.clone();
                        tokio::task::spawn_blocking(move || {
                            unified_diff_from_texts("/dev/null", &format!("b/{lbl}"), "", &text)
                        })
                        .await
                        .ok()
                        .flatten()
                        .map_or((None, 0, 0), |(d, a, r)| (Some(d), a, r))
                    } else {
                        (None, 0, 0)
                    }
                } else {
                    (None, 0, 0)
                }
            } else {
                (None, 0, 0)
            }
        }
        DiffBase::Session | DiffBase::Turn => {
            let old = match diff_base {
                DiffBase::Session => baseline.and_then(|b| b.session_content),
                DiffBase::Turn => baseline.and_then(|b| b.turn_content),
                DiffBase::Head => None,
            }
            .unwrap_or_default();
            let prefix = if diff_base == DiffBase::Session {
                "session"
            } else {
                "turn"
            };
            let new = content.clone().unwrap_or_default();
            let lbl = label_rel.clone();
            tokio::task::spawn_blocking(move || {
                unified_diff_from_texts(
                    &format!("{prefix}/{lbl}"),
                    &format!("now/{lbl}"),
                    &old,
                    &new,
                )
            })
            .await
            .ok()
            .flatten()
            .map_or((None, 0, 0), |(d, a, r)| (Some(d), a, r))
        }
    };

    Ok(FileInspectResponse {
        host: state.config.host_name.clone(),
        path: path_str,
        repo_root,
        rel_path,
        language: guess_language(&valid),
        diff_base,
        has_preexisting_dirty,
        redacted: false,
        deleted,
        binary,
        truncated,
        size_bytes,
        content,
        unified_diff,
        lines_added,
        lines_removed,
        touches,
    })
}

const MAX_TREE_ENTRIES: usize = 2_500;

pub async fn inspect_tree(
    state: &Arc<AppState>,
    raw_path: &str,
    depth: usize,
) -> Result<TreeResponse, StatusCode> {
    let valid = state
        .jail
        .validate(raw_path, false)
        .map_err(|_| StatusCode::FORBIDDEN)?;
    if !valid.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let max_depth = depth.clamp(1, 8);
    let root_str = valid.to_string_lossy().into_owned();
    let files_map = state.files_under_prefix(&root_str).await;

    let valid_c = valid.clone();
    let (entries, truncated) =
        tokio::task::spawn_blocking(move || build_tree_entries(&valid_c, max_depth, &files_map))
            .await
            .unwrap_or_default();

    Ok(TreeResponse {
        host: state.config.host_name.clone(),
        root: root_str,
        entries,
        truncated,
    })
}

fn dir_has_visible_child(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let child = entry.path();
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_ignored_dir_name(name) || is_hard_noise_path(&child) {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&child)
            && !meta.file_type().is_symlink()
        {
            return true;
        }
    }
    false
}

fn build_tree_entries(
    root: &Path,
    max_depth: usize,
    files_map: &HashMap<String, FileNode>,
) -> (Vec<TreeEntry>, bool) {
    let mut out: Vec<TreeEntry> = Vec::new();
    let mut seen_rel: HashSet<String> = HashSet::new();
    let truncated = collect_tree_bfs(root, max_depth, files_map, &mut seen_rel, &mut out);

    // Ensure every active/tracked file under `root` (and its ancestor directories) is present
    // even when deeper than `max_depth`, so changed/bloated/cloned/refactored files surface
    // immediately across arbitrary nesting depths.
    let mut active_nodes: Vec<&FileNode> = files_map.values().collect();
    active_nodes.sort_by(|a, b| a.path.cmp(&b.path));
    'nodes: for node in active_nodes {
        let child = Path::new(&node.path);
        let Ok(rel) = child.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().into_owned();
        if rel_str.is_empty() || is_hard_noise_path(child) {
            continue;
        }
        // Validate ancestors first so we never inject orphan files under ignored dirs (`dist/`, etc.).
        let mut ancestors: Vec<(PathBuf, String, String)> = Vec::new();
        let mut cur = PathBuf::new();
        if let Some(parent) = rel.parent() {
            for comp in parent.components() {
                let comp_str = comp.as_os_str().to_string_lossy();
                if comp_str.is_empty() || is_ignored_dir_name(&comp_str) {
                    continue 'nodes;
                }
                cur.push(comp);
                let dir_rel = cur.to_string_lossy().into_owned();
                ancestors.push((root.join(&cur), dir_rel, comp_str.into_owned()));
            }
        }
        for (abs, dir_rel, name) in ancestors {
            if seen_rel.insert(dir_rel.clone()) {
                out.push(TreeEntry {
                    path: abs.to_string_lossy().into_owned(),
                    rel_path: dir_rel,
                    name,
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
        if seen_rel.insert(rel_str.clone()) {
            let name = child
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&node.filename)
                .to_string();
            out.push(TreeEntry {
                path: node.path.clone(),
                rel_path: rel_str,
                name,
                is_dir: false,
                git_status: node.git_status.clone(),
                lines_added: node.lines_added,
                lines_removed: node.lines_removed,
                last_touched_ms: Some(node.last_touched_ms),
                last_action: Some(node.last_action),
                redacted: node.redacted || is_secret_path(child),
                has_children: false,
                line_count: node.line_count,
                baseline_line_count: node.baseline_line_count,
                clone_count: node.clones.len() as u16,
                signals: node.signals.clone(),
            });
        }
    }

    out.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    (out, truncated)
}

/// Level-order (BFS) tree walker so all siblings at shallow depths are always enumerated
/// before spending the entry budget on deeply nested subdirectories.
fn collect_tree_bfs(
    root: &Path,
    max_depth: usize,
    files_map: &HashMap<String, FileNode>,
    seen_rel: &mut HashSet<String>,
    out: &mut Vec<TreeEntry>,
) -> bool {
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));
    let mut truncated = false;

    while let Some((dir, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        if out.len() >= MAX_TREE_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();

        for child in children {
            if out.len() >= MAX_TREE_ENTRIES {
                truncated = true;
                break;
            }
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_ignored_dir_name(name) || is_hard_noise_path(&child) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&child) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let is_dir = meta.is_dir();
            let path_str = child.to_string_lossy().into_owned();
            let rel_path = child
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| name.to_string());

            let has_children = if is_dir {
                dir_has_visible_child(&child)
            } else {
                false
            };
            let node = files_map.get(&path_str);
            if seen_rel.insert(rel_path.clone()) {
                out.push(TreeEntry {
                    path: path_str,
                    rel_path,
                    name: name.to_string(),
                    is_dir,
                    git_status: node.and_then(|n| n.git_status.clone()),
                    lines_added: node.map_or(0, |n| n.lines_added),
                    lines_removed: node.map_or(0, |n| n.lines_removed),
                    last_touched_ms: node.map(|n| n.last_touched_ms),
                    last_action: node.map(|n| n.last_action),
                    redacted: is_secret_path(&child),
                    has_children,
                    line_count: node.and_then(|n| n.line_count),
                    baseline_line_count: node.and_then(|n| n.baseline_line_count),
                    clone_count: node.map_or(0, |n| n.clones.len() as u16),
                    signals: node.map(|n| n.signals.clone()).unwrap_or_default(),
                });
            }

            if is_dir && depth + 1 < max_depth {
                queue.push_back((child, depth + 1));
            }
        }
    }
    truncated
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_protocol::{CloneLink, PulseAction};

    #[test]
    fn tree_reports_has_children_and_injects_deep_active_files() {
        let root = std::env::temp_dir().join(format!(
            "runepulse-tree-test-{}-{}",
            std::process::id(),
            crate::state::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let deep = root.join("packages/dashboard/guest-kit/src/deep");
        std::fs::create_dir_all(&deep).unwrap();
        let deep_file = deep.join("widget.tsx");
        std::fs::write(&deep_file, "export const x = 1;\n").unwrap();
        let empty_dir = root.join("packages/dashboard/empty");
        std::fs::create_dir_all(&empty_dir).unwrap();

        let mut files_map = HashMap::new();
        files_map.insert(
            deep_file.to_string_lossy().into_owned(),
            FileNode {
                path: deep_file.to_string_lossy().into_owned(),
                repo_root: root.to_string_lossy().into_owned(),
                rel_path: "packages/dashboard/guest-kit/src/deep/widget.tsx".into(),
                folder: "packages/dashboard/guest-kit/src/deep".into(),
                filename: "widget.tsx".into(),
                last_action: PulseAction::Edit,
                last_agent_id: None,
                last_agent_label: None,
                touching_agents: vec![],
                git_status: Some("M".into()),
                lines_added: 24,
                lines_removed: 88,
                redacted: false,
                deleted: false,
                first_seen_ms: 1000,
                last_touched_ms: 2000,
                last_mutated_ms: Some(2000),
                touch_count: 3,
                last_line: Some(12),
                line_count: Some(360),
                baseline_line_count: Some(460),
                recent_mutations_3m: 1,
                thrash_score: 0,
                active_mutators: vec![],
                clones: vec![CloneLink {
                    peer_path: root.join("other.tsx").to_string_lossy().into_owned(),
                    shared_lines: 18,
                    line_start: 10,
                    peer_line_start: 20,
                    is_stem_twin: false,
                }],
                signals: FileSignals::default(),
            },
        );

        let (entries, truncated) = build_tree_entries(&root, 2, &files_map);
        assert!(!truncated);
        let gk = entries
            .iter()
            .find(|e| e.rel_path == "packages/dashboard/guest-kit")
            .expect("guest-kit injected");
        assert!(gk.is_dir);
        assert!(gk.has_children);

        let widget = entries
            .iter()
            .find(|e| e.rel_path == "packages/dashboard/guest-kit/src/deep/widget.tsx")
            .expect("deep active file injected beyond max_depth");
        assert_eq!(widget.line_count, Some(360));
        assert_eq!(widget.baseline_line_count, Some(460));
        assert_eq!(widget.clone_count, 1);

        // Lazy fetch of packages/dashboard returns guest-kit with has_children=true and empty with false
        let (sub, sub_trunc) =
            build_tree_entries(&root.join("packages/dashboard"), 1, &HashMap::new());
        assert!(!sub_trunc);
        let sub_gk = sub.iter().find(|e| e.rel_path == "guest-kit").unwrap();
        assert!(sub_gk.has_children);
        let sub_empty = sub.iter().find(|e| e.rel_path == "empty").unwrap();
        assert!(!sub_empty.has_children);

        let _ = std::fs::remove_dir_all(&root);
    }
}
