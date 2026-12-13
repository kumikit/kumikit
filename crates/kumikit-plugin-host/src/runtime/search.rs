//! `kumikit:host/search@0.5.0`: workspace text and fuzzy file-name search
//! (`docs/spec/04-plugin-host.md#search`, ADR 0050).
//!
//! Gated by `permissions.files` (`read-workspace` or `workspace`) and restricted to the
//! call's acting checkout root. Runs on `spawn_blocking`, skips binary files (NUL in the
//! first 8 KiB) and files larger than 4 MiB, enforces a 10 s deadline, and never follows
//! symlinks out of the acting root.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use ignore::overrides::{Override, OverrideBuilder};
use regex::RegexBuilder;

use super::bindings::base::kumikit::host::types::{Error, ErrorCode};
use super::bindings::host_v5::kumikit::host0_5_0::search::{
    self, LineMatch, TextOptions, TextResult,
};
use super::files::{canonical_workspace, io_err, parse_rel, rel_slash, resolve_existing};
use super::host::{HostState, err, kernel_err};

/// Host cap on matches returned by `search.text`.
pub const MAX_TEXT_MATCHES: usize = 2000;
/// Host cap on paths returned by `search.names`.
pub const MAX_NAME_MATCHES: usize = 500;
/// Maximum size of a single file scanned by `search.text` (4 MiB).
pub const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Prefix inspected for a NUL byte to detect binary files (8 KiB).
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Maximum character length of a returned line snippet.
const MAX_LINE_CHARS: usize = 500;
/// Default wall-clock deadline for one `search.text` call.
pub const SEARCH_DEADLINE: Duration = Duration::from_secs(10);
/// Upper bound on compiled regex size to prevent pathological memory use.
const REGEX_SIZE_LIMIT: usize = 4 * 1024 * 1024;

fn compile_globs(root: &Path, patterns: &[String]) -> Result<Option<Override>, Error> {
    let mut b = OverrideBuilder::new(root);
    let mut any = false;
    for raw in patterns {
        let pat = raw.trim();
        if pat.is_empty() {
            continue;
        }
        // Strip leading `!` so callers cannot invert include/exclude semantics; both lists
        // are positive glob sets applied explicitly below.
        if pat.starts_with('!') {
            return Err(err(
                ErrorCode::InvalidArgument,
                format!("glob pattern must not start with `!`: `{pat}`"),
            ));
        }
        b.add(pat).map_err(|e| {
            err(
                ErrorCode::InvalidArgument,
                format!("invalid glob `{pat}`: {e}"),
            )
        })?;
        any = true;
    }
    if !any {
        return Ok(None);
    }
    b.build()
        .map(Some)
        .map_err(|e| err(ErrorCode::InvalidArgument, format!("invalid globs: {e}")))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

/// Runs a text search under `start_dir` (which must be inside `canon_root`), checking
/// `deadline` against the injected monotonic clock `now`.
pub fn search_text_with_clock<F: FnMut() -> Instant>(
    canon_root: &Path,
    start_dir: &Path,
    options: &TextOptions,
    deadline: Duration,
    mut now: F,
) -> Result<TextResult, Error> {
    if options.query.is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "search query must not be empty",
        ));
    }

    let mut pattern = if options.regex {
        options.query.clone()
    } else {
        regex::escape(&options.query)
    };
    if options.whole_word {
        pattern = format!(r"\b(?:{pattern})\b");
    }
    let re = RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| err(ErrorCode::InvalidArgument, format!("invalid regex: {e}")))?;

    let include_globs = compile_globs(canon_root, &options.include)?;
    let exclude_globs = compile_globs(canon_root, &options.exclude)?;

    let cap = if options.max_matches == 0 {
        MAX_TEXT_MATCHES
    } else {
        (options.max_matches as usize).min(MAX_TEXT_MATCHES)
    };

    let started = now();
    let mut matches = Vec::new();
    let mut files_searched: u32 = 0;
    let mut truncated = false;
    let mut timed_out = false;

    let mut walker = WalkBuilder::new(start_dir);
    walker
        .hidden(!options.include_hidden)
        .git_ignore(options.respect_gitignore)
        .git_exclude(options.respect_gitignore)
        .git_global(false)
        .require_git(false)
        .parents(start_dir != canon_root)
        .follow_links(false)
        .sort_by_file_path(|a, b| a.cmp(b));

    let root_owned = canon_root.to_path_buf();
    let exclude_for_filter = exclude_globs.clone();
    walker.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        if is_dir && entry.file_name() == ".git" {
            return false;
        }
        if let Some(ex) = &exclude_for_filter
            && let Ok(rel) = entry.path().strip_prefix(&root_owned)
            && ex.matched(rel, is_dir).is_whitelist()
        {
            return false;
        }
        true
    });

    let mut buf = Vec::new();
    let mut head = [0u8; BINARY_SNIFF_BYTES];

    for entry in walker.build() {
        if now().saturating_duration_since(started) >= deadline {
            timed_out = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let Some(ft) = entry.file_type() else {
            continue;
        };
        // Skip directories and symlinks (never follow symlinks out of the root).
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        let full = entry.path();
        let Ok(rel) = full.strip_prefix(canon_root) else {
            continue;
        };
        if let Some(inc) = &include_globs
            && !inc.matched(rel, false).is_whitelist()
        {
            continue;
        }
        if let Some(ex) = &exclude_globs
            && ex.matched(rel, false).is_whitelist()
        {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(full) else {
            continue;
        };
        if meta.file_type().is_symlink() || meta.len() > MAX_FILE_BYTES {
            continue;
        }

        let Ok(mut file) = File::open(full) else {
            continue;
        };
        let n = match file.read(&mut head) {
            Ok(n) => n,
            Err(_) => continue,
        };
        if head[..n].contains(&0) {
            continue;
        }

        buf.clear();
        buf.extend_from_slice(&head[..n]);
        if n == BINARY_SNIFF_BYTES && file.read_to_end(&mut buf).is_err() {
            continue;
        }
        if buf.len() as u64 > MAX_FILE_BYTES {
            continue;
        }

        files_searched = files_searched.saturating_add(1);
        let rel_str = rel_slash(rel);
        let text = String::from_utf8_lossy(&buf);
        for (idx, raw_line) in text.split('\n').enumerate() {
            if idx & 255 == 255 && now().saturating_duration_since(started) >= deadline {
                timed_out = true;
                break;
            }
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if let Some(m) = re.find(line) {
                if matches.len() >= cap {
                    truncated = true;
                    break;
                }
                let column = u32::try_from(line[..m.start()].chars().count())
                    .unwrap_or(u32::MAX - 1)
                    .saturating_add(1);
                matches.push(LineMatch {
                    path: rel_str.clone(),
                    line: u32::try_from(idx).unwrap_or(u32::MAX - 1).saturating_add(1),
                    column,
                    text: truncate_chars(line, MAX_LINE_CHARS),
                });
            }
        }
        if truncated || timed_out {
            break;
        }
    }

    Ok(TextResult {
        matches,
        files_searched,
        truncated,
        timed_out,
    })
}

impl search::Host for HostState {
    async fn text(&mut self, path: String, options: TextOptions) -> Result<TextResult, Error> {
        let root = self.check_files_read("search.text")?;
        let rel = parse_rel(&path)?;
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_existing(&canon_root, &rel)?;
            let meta = fs::metadata(&target).map_err(io_err)?;
            if !meta.is_dir() && !meta.is_file() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "search path must be a directory or regular file",
                ));
            }
            search_text_with_clock(
                &canon_root,
                &target,
                &options,
                SEARCH_DEADLINE,
                Instant::now,
            )
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn names(&mut self, query: String, max: u32) -> Result<Vec<String>, Error> {
        let root = self.check_files_read("search.names")?;
        let cap = (max as usize).min(MAX_NAME_MATCHES);
        if cap == 0 {
            return Ok(Vec::new());
        }
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let (paths, _) = kumikit_kernel::files::list_ranked_files(&canon_root, &query, cap)
                .map_err(kernel_err)?;
            Ok(paths)
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn opts(query: &str) -> TextOptions {
        TextOptions {
            query: query.to_owned(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            include: Vec::new(),
            exclude: Vec::new(),
            respect_gitignore: true,
            include_hidden: false,
            max_matches: 100,
        }
    }

    #[test]
    fn literal_regex_case_and_whole_word() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        fs::write(
            root.join("code.rs"),
            "fn foo() {}\nfn foobar() {}\nlet FOO = 1;\n",
        )
        .unwrap();

        // Case-insensitive literal matches all three lines.
        let r = search_text_with_clock(&root, &root, &opts("foo"), SEARCH_DEADLINE, Instant::now)
            .unwrap();
        assert_eq!(r.matches.len(), 3);
        assert_eq!(r.files_searched, 1);
        assert!(!r.truncated);
        assert!(!r.timed_out);
        assert_eq!(r.matches[0].line, 1);
        assert_eq!(r.matches[0].column, 4);

        // Case-sensitive + whole-word matches only line 1.
        let mut o = opts("foo");
        o.case_sensitive = true;
        o.whole_word = true;
        let r = search_text_with_clock(&root, &root, &o, SEARCH_DEADLINE, Instant::now).unwrap();
        assert_eq!(r.matches.len(), 1);
        assert_eq!(r.matches[0].line, 1);
        assert_eq!(r.matches[0].text, "fn foo() {}");

        // Regex search.
        let mut o = opts(r"fn\s+\w+bar");
        o.regex = true;
        let r = search_text_with_clock(&root, &root, &o, SEARCH_DEADLINE, Instant::now).unwrap();
        assert_eq!(r.matches.len(), 1);
        assert_eq!(r.matches[0].line, 2);

        // Invalid regex returns InvalidArgument.
        let mut bad = opts("[unclosed");
        bad.regex = true;
        let e =
            search_text_with_clock(&root, &root, &bad, SEARCH_DEADLINE, Instant::now).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn globs_gitignore_hidden_binary_large_and_caps() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("vendor")).unwrap();
        fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();
        fs::write(root.join("src/a.rs"), "needle one\nneedle two\n").unwrap();
        fs::write(root.join("src/b.md"), "needle doc\n").unwrap();
        fs::write(root.join("vendor/v.rs"), "needle vendor\n").unwrap();
        fs::write(root.join("ignored.txt"), "needle ignored\n").unwrap();
        fs::write(root.join(".secret"), "needle hidden\n").unwrap();
        fs::write(root.join("bin.dat"), b"needle\0binary\n").unwrap();

        // Long line is capped at 500 chars.
        let long = format!("{}needle{}", "x".repeat(300), "y".repeat(300));
        fs::write(root.join("src/long.txt"), &long).unwrap();

        // File over 4 MiB is skipped.
        let big = vec![b'a'; (MAX_FILE_BYTES as usize) + 16];
        fs::write(root.join("huge.txt"), &big).unwrap();

        // Default respects gitignore, skips hidden, skips binary, skips >4 MiB.
        let r =
            search_text_with_clock(&root, &root, &opts("needle"), SEARCH_DEADLINE, Instant::now)
                .unwrap();
        let paths: Vec<&str> = r.matches.iter().map(|m| m.path.as_str()).collect();
        assert!(paths.contains(&"src/a.rs"));
        assert!(paths.contains(&"src/b.md"));
        assert!(paths.contains(&"vendor/v.rs"));
        assert!(paths.contains(&"src/long.txt"));
        assert!(!paths.contains(&"ignored.txt"));
        assert!(!paths.contains(&".secret"));
        assert!(!paths.contains(&"bin.dat"));
        assert!(!paths.contains(&"huge.txt"));
        let long_match = r.matches.iter().find(|m| m.path == "src/long.txt").unwrap();
        assert_eq!(long_match.text.chars().count(), MAX_LINE_CHARS);

        // Include and exclude globs.
        let mut o = opts("needle");
        o.include = vec!["*.rs".into()];
        o.exclude = vec!["vendor/**".into()];
        let r = search_text_with_clock(&root, &root, &o, SEARCH_DEADLINE, Instant::now).unwrap();
        assert_eq!(r.matches.len(), 2);
        assert!(r.matches.iter().all(|m| m.path == "src/a.rs"));

        // Turning off respect_gitignore and turning on include_hidden finds both.
        let mut o = opts("needle");
        o.respect_gitignore = false;
        o.include_hidden = true;
        let r = search_text_with_clock(&root, &root, &o, SEARCH_DEADLINE, Instant::now).unwrap();
        let paths: Vec<&str> = r.matches.iter().map(|m| m.path.as_str()).collect();
        assert!(paths.contains(&"ignored.txt"));
        assert!(paths.contains(&".secret"));

        // max_matches truncation.
        let mut o = opts("needle");
        o.max_matches = 2;
        let r = search_text_with_clock(&root, &root, &o, SEARCH_DEADLINE, Instant::now).unwrap();
        assert_eq!(r.matches.len(), 2);
        assert!(r.truncated);
    }

    #[test]
    fn deadline_triggers_timed_out_with_fake_clock() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        for i in 0..5 {
            fs::write(root.join(format!("f{i}.txt")), "needle\n").unwrap();
        }

        let base = Instant::now();
        let calls = Cell::new(0u64);
        let fake_now = || {
            let n = calls.get();
            calls.set(n + 1);
            // Call 0 = started, call 1 = root entry, call 2 = f0.txt, call 3 = past deadline.
            if n >= 3 {
                base + Duration::from_secs(11)
            } else {
                base + Duration::from_secs(n)
            }
        };

        let r = search_text_with_clock(&root, &root, &opts("needle"), SEARCH_DEADLINE, fake_now)
            .unwrap();
        assert!(r.timed_out);
        assert!(r.matches.len() < 5);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks_outside_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ws");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.txt"), "needle outside\n").unwrap();
        fs::write(root.join("inside.txt"), "needle inside\n").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linkdir")).unwrap();

        let canon_root = fs::canonicalize(&root).unwrap();
        let r = search_text_with_clock(
            &canon_root,
            &canon_root,
            &opts("needle"),
            SEARCH_DEADLINE,
            Instant::now,
        )
        .unwrap();
        assert_eq!(r.matches.len(), 1);
        assert_eq!(r.matches[0].path, "inside.txt");
    }
}
