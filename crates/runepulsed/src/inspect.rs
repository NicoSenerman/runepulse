use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use pulse_protocol::{DiffBase, FileInspectResponse, FileNode, TreeEntry, TreeResponse};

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
    let max_depth = depth.clamp(1, 5);
    let root_str = valid.to_string_lossy().into_owned();
    let files_map = state.files_under_prefix(&root_str).await;

    let valid_c = valid.clone();
    let entries = tokio::task::spawn_blocking(move || {
        let mut out: Vec<TreeEntry> = Vec::new();
        collect_tree(&valid_c, &valid_c, max_depth, 0, &files_map, &mut out);
        out.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        out
    })
    .await
    .unwrap_or_default();

    Ok(TreeResponse {
        host: state.config.host_name.clone(),
        root: root_str,
        entries,
    })
}

fn collect_tree(
    root: &Path,
    dir: &Path,
    max_depth: usize,
    depth: usize,
    files_map: &HashMap<String, FileNode>,
    out: &mut Vec<TreeEntry>,
) {
    if depth >= max_depth || out.len() >= 500 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    children.sort();

    for child in children {
        if out.len() >= 500 {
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

        let node = files_map.get(&path_str);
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
        });

        if is_dir {
            collect_tree(root, &child, max_depth, depth + 1, files_map, out);
        }
    }
}
