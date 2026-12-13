//! Shared workspace file listing and fuzzy path ranking used by both
//! `workspace.files.list` and `kumikit:host@0.5.0/search.names` (ADR 0050).

use std::path::{Path, PathBuf};

use crate::error::KernelResult;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".svelte-kit",
    ".next",
    ".nuxt",
    "__pycache__",
    ".venv",
    "venv",
];

const MAX_VISIT: usize = 20_000;

/// Lists workspace-relative file paths under `root`, ranked against `query` (fuzzy path
/// match, case-insensitive) and capped at `limit`.
///
/// Skips common VCS/build artifact directories, top-level `.gitignore` patterns, and
/// symlinks (never follows symlinks out of `root`). Returns `(paths, truncated)`.
pub fn list_ranked_files(
    root: &Path,
    query: &str,
    limit: usize,
) -> KernelResult<(Vec<String>, bool)> {
    if limit == 0 {
        return Ok((Vec::new(), false));
    }
    let query_lower = query.trim().to_ascii_lowercase();
    let ignored = load_simple_gitignore(root);
    let mut stack = vec![root.to_path_buf()];
    let mut scored: Vec<(u32, String)> = Vec::new();
    let mut visited = 0usize;
    let mut hit_visit_cap = false;

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
        children.sort();
        for path in children {
            visited += 1;
            if visited > MAX_VISIT {
                hit_visit_cap = true;
                break;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            // Never follow symlinks (prevents escaping the root or looping).
            if meta.file_type().is_symlink() {
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let is_dir = meta.is_dir();
            if is_dir && SKIP_DIRS.contains(&name) {
                continue;
            }
            if is_ignored(&rel_str, name, is_dir, &ignored) {
                continue;
            }
            if is_dir {
                stack.push(path);
            } else if meta.is_file() {
                if query_lower.is_empty() {
                    scored.push((0, rel_str));
                } else if let Some(score) = fuzzy_path_score(&rel_str, &query_lower) {
                    scored.push((score, rel_str));
                }
            }
        }
        if hit_visit_cap {
            break;
        }
    }

    if query_lower.is_empty() {
        scored.sort_by(|a, b| a.1.cmp(&b.1));
    } else {
        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.len().cmp(&b.1.len()))
                .then_with(|| a.1.cmp(&b.1))
        });
    }

    let truncated = hit_visit_cap || scored.len() > limit;
    scored.truncate(limit);
    Ok((scored.into_iter().map(|(_, p)| p).collect(), truncated))
}

/// Scores a workspace-relative path against a lowercased query. Lower scores rank higher;
/// `None` means the path does not match.
pub fn fuzzy_path_score(rel: &str, query_lower: &str) -> Option<u32> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let rel_lower = rel.to_ascii_lowercase();
    let name_lower = rel_lower.rsplit('/').next().unwrap_or(rel_lower.as_str());

    if name_lower == query_lower {
        return Some(0);
    }
    if name_lower.starts_with(query_lower) {
        return Some(100);
    }
    if let Some(pos) = name_lower.find(query_lower) {
        return Some(200 + u32::try_from(pos).unwrap_or(99).min(99));
    }
    if let Some(pos) = rel_lower.find(query_lower) {
        return Some(300 + u32::try_from(pos).unwrap_or(99).min(99));
    }

    // Fuzzy subsequence match across `rel_lower`, rewarding boundary hits and contiguous runs.
    let hay: Vec<char> = rel_lower.chars().collect();
    let needle: Vec<char> = query_lower.chars().collect();
    let mut hi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut penalty = 0u32;

    for &nc in &needle {
        let mut found = None;
        while hi < hay.len() {
            if hay[hi] == nc {
                found = Some(hi);
                hi += 1;
                break;
            }
            hi += 1;
        }
        let idx = found?;
        let is_boundary = idx == 0 || matches!(hay[idx - 1], '/' | '_' | '-' | '.');
        let is_consecutive = prev_match.is_some_and(|p| p + 1 == idx);
        if !is_boundary && !is_consecutive {
            let gap = prev_match.map_or(idx, |p| idx.saturating_sub(p + 1));
            penalty = penalty.saturating_add(2 + u32::try_from(gap).unwrap_or(50).min(50));
        }
        prev_match = Some(idx);
    }

    Some(500u32.saturating_add(penalty))
}

fn load_simple_gitignore(root: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(root.join(".gitignore")) else {
        return Vec::new();
    };
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .map(|l| l.trim_start_matches('/').to_owned())
        .collect()
}

fn is_ignored(rel: &str, name: &str, is_dir: bool, patterns: &[String]) -> bool {
    for pat in patterns {
        let dir_only = pat.ends_with('/');
        let p = pat.trim_end_matches('/');
        if dir_only && !is_dir {
            continue;
        }
        if let Some(ext) = p.strip_prefix("*.") {
            if name.ends_with(&format!(".{ext}")) {
                return true;
            }
        } else if p.contains('/') {
            if rel == p || rel.starts_with(&format!("{p}/")) {
                return true;
            }
        } else if name == p {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ranking_prefers_exact_then_prefix_then_substring_then_subsequence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/utils")).unwrap();
        std::fs::write(root.join("src/utils/search.rs"), "").unwrap();
        std::fs::write(root.join("src/search_index.rs"), "").unwrap();
        std::fs::write(root.join("src/my_search.rs"), "").unwrap();
        std::fs::write(root.join("src/s_e_a_r_c_h.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();

        let (results, truncated) = list_ranked_files(root, "search", 10).unwrap();
        assert!(!truncated);
        // `search.rs` (prefix) and `search_index.rs` (prefix) before `my_search.rs`
        // (filename substring) before `s_e_a_r_c_h.rs` (subsequence).
        assert_eq!(
            results,
            vec![
                "src/search_index.rs",
                "src/utils/search.rs",
                "src/my_search.rs",
                "src/s_e_a_r_c_h.rs",
            ]
        );
    }

    #[test]
    fn fuzzy_subsequence_matches_across_segments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("web/kernel/src")).unwrap();
        std::fs::write(root.join("web/kernel/src/BranchPicker.svelte"), "").unwrap();
        std::fs::write(root.join("web/kernel/src/other.ts"), "").unwrap();

        let (results, _) = list_ranked_files(root, "bp", 10).unwrap();
        assert_eq!(results, vec!["web/kernel/src/BranchPicker.svelte"]);
    }
}
