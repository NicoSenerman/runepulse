use std::path::{Component, Path};

/// Directories always excluded across FS watching, hooks, and tree browsing
/// (VCS internals, dependency trees, framework/runtime caches, test reports).
pub fn is_hard_ignored_dir_name(name: &str) -> bool {
    if name.ends_with(".egg-info") || name.starts_with("miniflare-") {
        return true;
    }
    matches!(
        name,
        ".git"
            | ".hg"
            | ".svn"
            | ".jj"
            | "node_modules"
            | "target"
            | ".venv"
            | "venv"
            | ".next"
            | ".nuxt"
            | ".svelte-kit"
            | ".astro"
            | ".vite"
            | ".turbo"
            | ".parcel-cache"
            | ".cache"
            | ".wrangler"
            | ".open-next"
            | ".cloudflare"
            | ".vercel"
            | ".netlify"
            | ".output"
            | ".angular"
            | ".nx"
            | ".pnpm-store"
            | ".yarn"
            | ".react-router"
            | ".contentlayer"
            | ".docusaurus"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".tox"
            | ".nox"
            | ".playwright"
            | "playwright-report"
            | "test-results"
            | "blob-report"
            | ".nyc_output"
            | ".gradle"
            | ".zig-cache"
            | "zig-out"
            | ".direnv"
            | ".devenv"
            | ".codegraph"
            | ".tmp"
    )
}

/// Additional build/output directories excluded from Layer-3 FS watching and tree walks,
/// while still allowing explicit agent file hooks if an agent intentionally edits inside them.
pub fn is_fs_ignored_dir_name(name: &str) -> bool {
    is_hard_ignored_dir_name(name) || matches!(name, "dist" | "build" | "out" | "coverage" | "tmp")
}

/// True if `name` is an ephemeral database journal, editor swap/backup, lock/socket, or compiled
/// artifact that should never materialize as a source-file orb.
pub fn is_hard_noise_filename(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    if matches!(name, ".DS_Store" | "Thumbs.db" | "Desktop.ini" | "4913") {
        return true;
    }
    if name.starts_with(".#")
        || name.starts_with(".~")
        || name.starts_with("._")
        || name.starts_with("--")
        || (name.starts_with('#') && name.ends_with('#'))
        || is_rsync_temp_name(name)
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if lower.contains(".timestamp-") && (lower.ends_with(".mjs") || lower.ends_with(".js")) {
        return true;
    }
    lower.ends_with('~')
        || lower.ends_with(".swp")
        || lower.ends_with(".swo")
        || lower.ends_with(".swn")
        || lower.ends_with(".swx")
        || lower.ends_with(".tmp")
        || lower.contains(".tmp.")
        || lower.ends_with(".temp")
        || lower.ends_with(".bak")
        || lower.ends_with(".orig")
        || lower.ends_with(".rej")
        || lower.ends_with(".part")
        || lower.ends_with(".partial")
        || lower.ends_with(".crdownload")
        || lower.ends_with(".sqlite")
        || lower.ends_with(".sqlite3")
        || lower.ends_with(".sqlite-wal")
        || lower.ends_with(".sqlite-shm")
        || lower.ends_with(".sqlite-journal")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
        || lower.ends_with(".db-journal")
        || lower.ends_with(".wal")
        || lower.ends_with(".shm")
        || lower.ends_with(".ldb")
        || lower.ends_with(".sst")
        || lower.ends_with(".pid")
        || lower.ends_with(".sock")
        || lower.ends_with(".lck")
        || lower.ends_with(".tsbuildinfo")
        || lower.ends_with(".pyc")
        || lower.ends_with(".pyo")
        || lower.ends_with(".o")
        || lower.ends_with(".obj")
        || lower.ends_with(".a")
        || lower.ends_with(".so")
        || lower.ends_with(".dylib")
        || lower.ends_with(".dll")
        || lower.ends_with(".class")
        || lower.ends_with(".rlib")
        || lower.ends_with(".rmeta")
        || lower.ends_with(".profraw")
        || lower.ends_with(".gcda")
        || lower.ends_with(".gcno")
}

/// Detects rsync atomic staging files like `.guide.md.Ab12Cd` / `.helper.cjs.Xy98Zw`
/// while preserving real dotfiles like `.env.backup`, `.env.local`, or `.npmrc.sample`.
fn is_rsync_temp_name(name: &str) -> bool {
    if !name.starts_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.starts_with(".env.") {
        return false;
    }
    let rest = &name[1..];
    let Some((prefix, suffix)) = rest.rsplit_once('.') else {
        return false;
    };
    !prefix.is_empty()
        && suffix.len() == 6
        && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        && suffix
            .bytes()
            .any(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// Detects extensionless >=32-char lowercase hex CAS blob names (e.g. R2/Miniflare blobs).
fn is_hex_blob_name(name: &str) -> bool {
    name.len() >= 32
        && !name.contains('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Tier 1 filter: applied to ALL ingestion paths (FS watcher, hooks, pitui_tap, tree).
pub fn is_hard_noise_path(path: &Path) -> bool {
    for comp in path.components() {
        if let Component::Normal(os) = comp
            && let Some(s) = os.to_str()
            && is_hard_ignored_dir_name(s)
        {
            return true;
        }
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && (is_hard_noise_filename(name) || is_hex_blob_name(name))
    {
        return true;
    }
    false
}

/// Tier 2 filter: applied ONLY to Layer-3 FS watcher events (not explicit agent hooks).
pub fn is_fs_only_noise_path(path: &Path) -> bool {
    if is_hard_noise_path(path) {
        return true;
    }
    let mut normal_idx = 0usize;
    for comp in path.components() {
        if let Component::Normal(os) = comp {
            let idx = normal_idx;
            normal_idx += 1;
            if let Some(s) = os.to_str()
                && !(idx == 0 && s == "tmp")
                && is_fs_ignored_dir_name(s)
            {
                return true;
            }
        }
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".log")
            || lower.ends_with(".map")
            || lower.ends_with(".db")
            || lower.starts_with("dev-")
            || is_lockfile_name(name)
        {
            return true;
        }
    }
    false
}

pub fn is_lockfile_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lock"
            | "bun.lockb"
            | "poetry.lock"
            | "uv.lock"
            | "go.sum"
            | "flake.lock"
            | "composer.lock"
            | "gemfile.lock"
    )
}

pub fn is_lockfile_or_generated_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_lockfile_name(name)
        || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".d.ts")
        || lower.ends_with(".generated.ts")
        || lower.ends_with(".generated.rs")
        || lower.ends_with(".pb.go")
        || lower.ends_with(".pb.rs")
        || lower.ends_with(".snap")
}

/// Only fingerprint real source-code files for Harmonic Clone Chords (never JSON/TOML/lock/markdown).
pub fn is_clone_eligible_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_lockfile_or_generated_name(name) {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "go"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "hpp"
            | "java"
            | "kt"
            | "swift"
            | "rb"
            | "php"
            | "cs"
            | "zig"
            | "svelte"
            | "vue"
            | "astro"
            | "sh"
            | "bash"
    )
}

/// Skip caching giant lockfiles or generated bundles in `BaselineCache`.
pub fn is_baseline_skipped_path(path: &Path) -> bool {
    is_hard_noise_path(path)
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_lockfile_or_generated_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_wrangler_miniflare_astro_sqlite_and_hex_blobs() {
        assert!(is_hard_noise_path(Path::new(
            "/repo/.wrangler/state/v3/cache/miniflare-CacheObject/9f458c0.sqlite-wal"
        )));
        assert!(is_hard_noise_path(Path::new(
            "/repo/miniflare-KVNamespaceObject/metadata.sqlite-shm"
        )));
        assert!(is_hard_noise_path(Path::new("/repo/.astro/types.d.ts")));
        assert!(is_hard_noise_path(Path::new(
            "/repo/blobs/fd30f6240015c99ca27ade46e5d43668fd2bf98ca56000001a298d5c7bb"
        )));
        assert!(is_hard_noise_path(Path::new("/repo/src/foo.rs.tmp.12345")));
        assert!(is_hard_noise_path(Path::new(
            "/repo/web/vitest.config.ts.timestamp-1798150000-abcdef.mjs"
        )));
        assert!(is_hard_noise_path(Path::new("/repo/docs/.guide.md.Ab12Cd")));
        assert!(is_hard_noise_path(Path::new("/repo/--scene")));
        assert!(is_fs_only_noise_path(Path::new("/repo/tmp/dev-CKnIc5")));
        assert!(is_fs_only_noise_path(Path::new("/repo/dist/bundle.js")));
        assert!(is_fs_only_noise_path(Path::new("/repo/pnpm-lock.yaml")));

        assert!(!is_hard_noise_path(Path::new(
            "/repo/src/orderDraft.test.ts"
        )));
        assert!(!is_fs_only_noise_path(Path::new(
            "/repo/src/orderDraft.test.ts"
        )));
        assert!(!is_hard_noise_path(Path::new("/repo/.env.local")));
        assert!(!is_hard_noise_path(Path::new("/repo/.env.backup")));
        assert!(!is_hard_noise_path(Path::new("/repo/.npmrc.sample")));
    }

    #[test]
    fn clone_eligibility_filters_configs_and_lockfiles() {
        assert!(is_clone_eligible_path(Path::new("/repo/src/parser.rs")));
        assert!(is_clone_eligible_path(Path::new(
            "/repo/src/billing/page.tsx"
        )));
        assert!(!is_clone_eligible_path(Path::new("/repo/package.json")));
        assert!(!is_clone_eligible_path(Path::new("/repo/tsconfig.json")));
        assert!(!is_clone_eligible_path(Path::new("/repo/Cargo.lock")));
        assert!(!is_clone_eligible_path(Path::new("/repo/types.d.ts")));
        assert!(!is_clone_eligible_path(Path::new("/repo/README.md")));
    }
}
