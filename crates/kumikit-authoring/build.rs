//! Embeds the plugin authoring sources (ADR 0049): the guides in `docs/plugin-authoring/`,
//! the templates in `templates/`, the JSON Schemas in `sdk/schema/`, the newest UI SDK API
//! snapshot in `web/sdk/api/`, the UI SDK's TypeScript API, and the WIT packages the Rust
//! SDK crates carry (the current ones). It also reads the versions guides refer to.

// A build script reports failure by panicking, and talks to cargo on stdout.
#![allow(clippy::expect_used, clippy::print_stdout)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Directories and files inside a template that are build output, not template.
const SKIP: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "package-lock.json",
    "Cargo.lock",
    "plugin.wasm",
];

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .expect("the crate is in crates/")
        .to_path_buf();
    let mut files: Vec<(String, PathBuf)> = Vec::new();

    for dir in ["docs/plugin-authoring", "templates", "sdk/schema"] {
        watch(&root.join(dir));
        walk(&root, &root.join(dir), &mut files);
    }
    // The newest UI SDK API snapshot: it applies to every later SDK version.
    let api = root.join("web/sdk/api");
    watch(&api);
    let newest = newest_version(&api).expect("web/sdk/api has a version");
    walk(&root, &api.join(&newest), &mut files);
    for f in ["panel.ts", "index.ts"] {
        let p = root.join("web/sdk/src").join(f);
        watch(&p);
        files.push((format!("web/sdk/src/{f}"), p));
    }
    // The WIT packages the SDK crates carry: the versions plugins build against now.
    let mut wit_dirs = std::collections::BTreeSet::new();
    for sdk in ["sdk/rust", "sdk/rust-provider", "sdk/rust-tool"] {
        let dir = root.join(sdk).join("wit");
        watch(&dir);
        for e in std::fs::read_dir(&dir).expect("SDK wit folder").flatten() {
            if e.path().is_dir() {
                wit_dirs.insert(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    for d in &wit_dirs {
        let dir = root.join("wit").join(d);
        watch(&dir);
        for e in sorted(&dir) {
            if e.extension().is_some_and(|x| x == "wit") {
                let name = e.file_name().expect("a file").to_string_lossy();
                files.push((format!("wit/{d}/{name}"), e));
            }
        }
    }

    let templates = templates(&files);

    let mut out = String::from("/// Every embedded file: its repository path and contents.\n");
    out.push_str("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (rel, path) in &files {
        writeln!(
            out,
            "    ({rel:?}, include_bytes!({:?})),",
            path.display().to_string()
        )
        .expect("writing to a string");
    }
    out.push_str("];\n\n");

    let version = |file: &str, key: &str| -> String {
        let p = root.join(file);
        watch(&p);
        let text = std::fs::read_to_string(&p).expect("readable");
        text.lines()
            .find_map(|l| {
                let l = l.trim();
                let rest = l.strip_prefix(key)?.trim_start();
                let rest = rest.strip_prefix(['=', ':'])?.trim();
                Some(rest.trim_end_matches(',').trim_matches('"').to_owned())
            })
            .unwrap_or_else(|| panic!("{file} has no {key}"))
    };
    let plugin_api = {
        let p = root.join("crates/kumikit-plugin-host/src/manifest.rs");
        watch(&p);
        let text = std::fs::read_to_string(&p).expect("readable");
        let line = text
            .lines()
            .find(|l| l.starts_with("pub const PLUGIN_API"))
            .expect("PLUGIN_API is defined");
        let args = line
            .split_once("Version::new(")
            .and_then(|(_, r)| r.split_once(')'))
            .expect("PLUGIN_API is a Version::new(..)")
            .0;
        args.split(',').map(str::trim).collect::<Vec<_>>().join(".")
    };
    // `0.1.3` → `0.1`: what a Cargo dependency or an `api` range names.
    let minor = |v: &str| v.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
    let plugin_sdk = version("sdk/rust/Cargo.toml", "version");
    let provider_sdk = version("sdk/rust-provider/Cargo.toml", "version");
    let tool_sdk = version("sdk/rust-tool/Cargo.toml", "version");
    let vars = [
        ("plugin_sdk_req", minor(&plugin_sdk)),
        ("plugin_sdk_version", plugin_sdk),
        ("provider_sdk_req", minor(&provider_sdk)),
        ("provider_sdk_version", provider_sdk),
        ("tool_sdk_req", minor(&tool_sdk)),
        ("tool_sdk_version", tool_sdk),
        (
            "ui_sdk_version",
            version("web/sdk/package.json", "\"version\""),
        ),
        ("ui_api_range", format!("^{newest}")),
        ("ui_api", newest),
        ("plugin_api_range", format!("^{}", minor(&plugin_api))),
        ("plugin_api", plugin_api),
    ];
    out.push_str("/// The versions guides and templates refer to, by placeholder name.\n");
    out.push_str("pub static VERSIONS: &[(&str, &str)] = &[\n");
    for (k, v) in &vars {
        writeln!(out, "    ({k:?}, {v:?}),").expect("writing to a string");
    }
    out.push_str("];\n");

    out.push_str("\n/// Every template, read from its `kumikit-template.toml`.\n");
    out.push_str("pub static TEMPLATES: &[crate::Template] = &[\n");
    for (dir, t) in &templates {
        writeln!(
            out,
            "    crate::Template {{ kind: {:?}, summary: {:?}, needs: &{:?}, packages: &[{}], replace: &{:?}, dir: {dir:?} }},",
            t.kind,
            t.summary,
            t.needs,
            t.packages
                .iter()
                .map(|p| format!(
                    "crate::Package {{ dir: {:?}, id: {:?}, side: crate::Side::{} }}",
                    p.dir,
                    p.id,
                    match p.side.as_str() {
                        "core" => "Core",
                        "ui" => "Ui",
                        other => panic!("templates/{dir}: side `{other}` is not core or ui"),
                    }
                ))
                .collect::<Vec<_>>()
                .join(", "),
            t.replace.iter().collect::<Vec<_>>(),
        )
        .expect("writing to a string");
    }
    out.push_str("];\n");

    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("embedded.rs");
    std::fs::write(dest, out).expect("OUT_DIR is writable");
}

fn watch(p: &Path) {
    println!("cargo::rerun-if-changed={}", p.display());
}

fn sorted(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for p in sorted(dir) {
        let name = p
            .file_name()
            .expect("an entry")
            .to_string_lossy()
            .into_owned();
        if SKIP.contains(&name.as_str())
            || name.ends_with(".kkp")
            || name.ends_with(".key")
            || name.ends_with(".tsbuildinfo")
        {
            continue;
        }
        if p.is_dir() {
            walk(root, &p, files);
        } else {
            let rel = p
                .strip_prefix(root)
                .expect("inside the repository")
                .to_string_lossy()
                .replace('\\', "/");
            files.push((rel, p));
        }
    }
}

/// The highest `x.y.z` directory name in `dir`.
fn newest_version(dir: &Path) -> Option<String> {
    let parse = |s: &str| -> Option<(u64, u64, u64)> {
        let mut it = s.split('.').map(|p| p.parse::<u64>().ok());
        Some((it.next()??, it.next()??, it.next()??))
    };
    sorted(dir)
        .into_iter()
        .filter(|p| p.is_dir())
        .filter_map(|p| {
            let n = p.file_name()?.to_string_lossy().into_owned();
            Some((parse(&n)?, n))
        })
        .max()
        .map(|(_, n)| n)
}

/// A template's `kumikit-template.toml`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateFile {
    kind: String,
    summary: String,
    #[serde(default)]
    needs: Vec<String>,
    packages: Vec<PackageEntry>,
    #[serde(default)]
    replace: std::collections::BTreeMap<String, String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageEntry {
    dir: String,
    id: String,
    side: String,
}

/// The templates among the embedded files, by folder, in `init`'s order of kinds.
fn templates(files: &[(String, PathBuf)]) -> Vec<(String, TemplateFile)> {
    let mut out: Vec<(String, TemplateFile)> = files
        .iter()
        .filter_map(|(rel, path)| {
            let dir = rel
                .strip_prefix("templates/")?
                .strip_suffix("/kumikit-template.toml")?;
            let text = std::fs::read_to_string(path).expect("readable");
            let t: TemplateFile = toml::from_str(&text).unwrap_or_else(|e| panic!("{rel}: {e}"));
            Some((dir.to_owned(), t))
        })
        .collect();
    let order = ["provider-acp", "core-rust", "ui-panel", "core-and-ui"];
    out.sort_by_key(|(_, t)| {
        order
            .iter()
            .position(|k| *k == t.kind)
            .unwrap_or(order.len())
    });
    out
}
