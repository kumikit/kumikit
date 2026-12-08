//! Plugin authoring guidance and templates (`docs/spec/10-distribution.md#authoring`,
//! ADR 0049).
//!
//! Everything here is embedded at build time from the repository, so it always matches the
//! SDKs and interfaces this Kumikit was built with: the curated guides in
//! `docs/plugin-authoring/`, the templates in `templates/`, the manifest JSON Schemas, the
//! UI SDK's slots, tokens and TypeScript API, and the current WIT packages. `kumikit plugin
//! docs`, `kumikit plugin init` and `kumikit plugin skill` read it; the crate does no I/O.

use std::collections::BTreeMap;

use serde::Deserialize;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}

/// A guide topic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Topic {
    /// Its name: `kumikit plugin docs <name>`.
    pub name: &'static str,
    /// One line about it.
    pub summary: &'static str,
}

/// Every topic, in reading order. Each has a guide, `docs/plugin-authoring/<name>.md`.
pub const TOPICS: &[Topic] = &[
    Topic {
        name: "overview",
        summary: "What plugins are, which kind to write, and the commands for each step",
    },
    Topic {
        name: "core-rust",
        summary: "A core plugin in Rust: the SDK crates, worlds, host calls, building",
    },
    Topic {
        name: "provider-acp",
        summary: "An agent provider for an ACP agent, as a manifest with no code",
    },
    Topic {
        name: "tool-plugin",
        summary: "Tools agents can call through the tool gateway",
    },
    Topic {
        name: "ui-panel",
        summary: "A sandboxed UI panel (iframe): slots, the bridge, what it may call",
    },
    Topic {
        name: "ui-inline",
        summary: "An inline UI module (trusted code in the app's page)",
    },
    Topic {
        name: "manifest-core",
        summary: "plugin.toml for core plugins, with its JSON Schema",
    },
    Topic {
        name: "manifest-ui",
        summary: "plugin.toml for UI plugins, with its JSON Schema",
    },
    Topic {
        name: "wit",
        summary: "The current WIT packages and worlds; `wit/<package>` prints one",
    },
    Topic {
        name: "ui-sdk",
        summary: "The UI SDK and its slots; `ui-sdk/panel` and `ui-sdk/index` print the API",
    },
    Topic {
        name: "tokens",
        summary: "Theme tokens (--kk-*) a UI plugin styles itself with",
    },
    Topic {
        name: "local-dev",
        summary: "The local loop: check, add --replace, Reload, logs",
    },
    Topic {
        name: "publish",
        summary: "Signing, releases and registry entries",
    },
];

/// An embedded file by repository path (`templates/core-plugin-rust/Cargo.toml`).
pub fn file(path: &str) -> Option<&'static [u8]> {
    embedded::FILES
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, b)| *b)
}

fn text(path: &str) -> Option<&'static str> {
    file(path).and_then(|b| std::str::from_utf8(b).ok())
}

/// The versions guides refer to: `plugin_sdk_version`, `provider_sdk_version`,
/// `tool_sdk_version` (the Rust SDK crates), `ui_sdk_version` (`@kumikit/ui-sdk`),
/// `ui_api` (the newest UI SDK API snapshot) and `plugin_api` (the kernel plugin API).
pub fn version(name: &str) -> Option<&'static str> {
    embedded::VERSIONS
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| *v)
}

/// The current WIT package directories (`kumikit-host@0.2.0`, …): those the SDK crates
/// carry.
pub fn wit_packages() -> Vec<&'static str> {
    let mut out: Vec<&str> = embedded::FILES
        .iter()
        .filter_map(|(p, _)| p.strip_prefix("wit/")?.split('/').next())
        .collect();
    out.dedup();
    out
}

/// The newest current version of a WIT package (`kumikit-provider` → `0.2.0`).
pub fn wit_version(package: &str) -> Option<String> {
    wit_packages()
        .into_iter()
        .filter_map(|d| {
            let (name, v) = d.split_once('@')?;
            (name == package).then(|| v.to_owned())
        })
        .max_by_key(|v| semver_key(v))
}

fn semver_key(v: &str) -> Vec<u64> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// Replaces `{{name}}` with a version ([`version`]), `{{wit.<package>}}` with the newest
/// version of a WIT package, or a value from `vars`. Unknown names are left as they are.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = after[..end].trim();
        let value = vars
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_owned())
            .or_else(|| version(key).map(str::to_owned))
            .or_else(|| wit_version(key.strip_prefix("wit.")?));
        match value {
            Some(v) => out.push_str(&v),
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn guide(name: &str) -> Option<String> {
    text(&format!("docs/plugin-authoring/{name}.md")).map(|t| render(t, &[]))
}

fn fenced(lang: &str, path: &str, body: &str) -> String {
    format!("\n## `{path}`\n\n```{lang}\n{}\n```\n", body.trim_end())
}

/// A topic's text: its guide followed by the machine-readable sources it covers. Besides
/// [`TOPICS`], it answers `wit/<package>` or `wit/<package>@<version>` (the package's WIT
/// files), `ui-sdk/panel` and `ui-sdk/index` (the UI SDK's TypeScript API) and
/// `schema/<name>` (a JSON Schema). `None` for an unknown topic.
pub fn topic(name: &str) -> Option<String> {
    if let Some(pkg) = name.strip_prefix("wit/") {
        let dirs: Vec<&str> = wit_packages()
            .into_iter()
            .filter(|d| *d == pkg || d.split_once('@').is_some_and(|(n, _)| n == pkg))
            .collect();
        if dirs.is_empty() {
            return None;
        }
        let mut out = format!("# WIT: {pkg}\n");
        for d in dirs {
            for (path, bytes) in embedded::FILES {
                if path.starts_with(&format!("wit/{d}/")) {
                    out.push_str(&fenced("wit", path, &String::from_utf8_lossy(bytes)));
                }
            }
        }
        return Some(out);
    }
    if let Some(module) = name.strip_prefix("ui-sdk/") {
        let path = match module {
            "panel" => "web/sdk/src/panel.ts",
            "index" => "web/sdk/src/index.ts",
            _ => return None,
        };
        let entry = if module == "panel" {
            "@kumikit/ui-sdk/panel"
        } else {
            "@kumikit/ui-sdk"
        };
        return Some(format!(
            "# `{entry}` (UI SDK {})\n{}",
            version("ui_sdk_version").unwrap_or_default(),
            fenced("ts", path, text(path)?)
        ));
    }
    if let Some(schema) = name.strip_prefix("schema/") {
        let path = format!("sdk/schema/{schema}.schema.json");
        return Some(fenced("json", &path, text(&path)?));
    }
    TOPICS.iter().find(|t| t.name == name)?;
    let mut out = guide(name)?;
    let api = |f: &str| format!("web/sdk/api/{}/{f}", version("ui_api").unwrap_or_default());
    match name {
        "overview" => {
            out.push_str("\n## Templates\n\n");
            for t in templates() {
                out.push_str(&format!(
                    "- `kumikit plugin init {} <name>`: {}\n",
                    t.kind, t.summary
                ));
            }
            out.push_str("\n## Topics\n\n");
            out.push_str(&index());
        }
        "manifest-core" => {
            let p = "sdk/schema/plugin-manifest.schema.json";
            out.push_str(&fenced("json", p, text(p)?));
        }
        "manifest-ui" => {
            let p = "sdk/schema/ui-plugin-manifest.schema.json";
            out.push_str(&fenced("json", p, text(p)?));
        }
        "wit" => {
            out.push_str("\n## Current packages\n\n");
            for d in wit_packages() {
                let files: Vec<&str> = embedded::FILES
                    .iter()
                    .filter_map(|(p, _)| p.strip_prefix(&format!("wit/{d}/")))
                    .collect();
                out.push_str(&format!("- `{d}`: {}\n", files.join(", ")));
            }
        }
        "ui-sdk" => {
            let p = api("slots.json");
            out.push_str(&fenced("json", &p, text(&p)?));
        }
        "tokens" => {
            let p = api("tokens.json");
            out.push_str(&fenced("json", &p, text(&p)?));
        }
        _ => {}
    }
    Some(out)
}

/// The topic list, one per line, as `kumikit plugin docs` prints it without a topic.
pub fn index() -> String {
    let mut out = String::new();
    for t in TOPICS {
        out.push_str(&format!("- `{}`: {}\n", t.name, t.summary));
    }
    out.push_str(
        "\nAlso: `wit/<package>` (for example `wit/kumikit-host`), `ui-sdk/panel`, \
         `ui-sdk/index`, `schema/plugin-manifest`, `schema/ui-plugin-manifest`, \
         `schema/theme`.\n",
    );
    out
}

/// A template `kumikit plugin init` can generate.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Template {
    /// The kind given to `init`: `provider-acp`, `core-rust`, `ui-panel`, `core-and-ui`.
    pub kind: String,
    /// One line about it.
    pub summary: String,
    /// What building it needs, besides `kumikit`.
    #[serde(default)]
    pub needs: Vec<String>,
    /// The plugin packages it builds.
    pub packages: Vec<Package>,
    /// Literal strings replaced in every text file, with patterns over `{id}`, `{name}`,
    /// `{name_snake}` and `{publisher}`.
    #[serde(default)]
    pub replace: BTreeMap<String, String>,
    /// The directory under `templates/`, set when it is read.
    #[serde(skip)]
    pub dir: String,
}

/// A plugin package inside a template.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// The folder with its `plugin.toml`, relative to the project.
    pub dir: String,
    /// Its id, a pattern like the replacements.
    pub id: String,
    /// `core` or `ui`.
    pub side: Side,
}

/// Where a package is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// A core plugin, installed into the core.
    Core,
    /// A UI plugin, installed into this computer's client plugin store.
    Ui,
}

/// The file in a template folder that describes it; `init` does not copy it.
pub const TEMPLATE_FILE: &str = "kumikit-template.toml";

/// Every template, by kind.
pub fn templates() -> Vec<Template> {
    let mut out: Vec<Template> = embedded::FILES
        .iter()
        .filter_map(|(p, bytes)| {
            let dir = p
                .strip_prefix("templates/")?
                .strip_suffix(&format!("/{TEMPLATE_FILE}"))?;
            let mut t: Template = toml::from_str(std::str::from_utf8(bytes).ok()?).ok()?;
            t.dir = dir.to_owned();
            Some(t)
        })
        .collect();
    let order = ["provider-acp", "core-rust", "ui-panel", "core-and-ui"];
    out.sort_by_key(|t| {
        order
            .iter()
            .position(|k| *k == t.kind)
            .unwrap_or(order.len())
    });
    out
}

/// A problem with `init`'s arguments.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InitError {
    /// No template has this kind.
    #[error("no template `{0}`; kinds: {1}")]
    UnknownKind(String, String),
    /// The project name is not lowercase letters, digits and dashes starting with a letter.
    #[error(
        "`{0}` is not a project name: use lowercase letters, digits and dashes, starting with a letter"
    )]
    BadName(String),
    /// The id is not `<publisher>.<name>`.
    #[error(
        "`{0}` is not a plugin id: use <publisher>.<name>, lowercase letters, digits and dashes"
    )]
    BadId(String),
}

/// One generated file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedFile {
    /// Path relative to the project, with `/`.
    pub path: String,
    /// Contents.
    pub contents: Vec<u8>,
    /// Whether it is a script to mark executable.
    pub executable: bool,
}

fn is_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// Whether `name` can name a project (and its crate and npm package).
pub fn is_project_name(name: &str) -> bool {
    is_word(name) && name.starts_with(|c: char| c.is_ascii_lowercase()) && !name.contains("--")
}

/// Whether `id` is `<publisher>.<name>`, each lowercase letters, digits and dashes.
pub fn is_plugin_id(id: &str) -> bool {
    id.split_once('.')
        .is_some_and(|(p, n)| is_word(p) && is_word(n))
}

/// Replaces every key of `map` in `text` in one pass, longest key first, so a replacement
/// is never replaced again.
fn replace_all(text: &str, map: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'scan: while i < text.len() {
        for (from, to) in map {
            if text[i..].starts_with(from.as_str()) {
                out.push_str(to);
                i += from.len();
                continue 'scan;
            }
        }
        let ch = text[i..].chars().next().unwrap_or('\u{fffd}');
        out.push(ch);
        i += ch.len_utf8().max(1);
    }
    out
}

/// The files of a new project of `kind` named `name` (folder, crate and npm package) with
/// plugin id `id` (default `local.<name>`): the template's files with its names replaced,
/// plus an `AGENTS.md` describing the local loop.
pub fn generate(kind: &str, name: &str, id: Option<&str>) -> Result<Vec<GeneratedFile>, InitError> {
    let all = templates();
    let Some(t) = all.iter().find(|t| t.kind == kind) else {
        let kinds: Vec<&str> = all.iter().map(|t| t.kind.as_str()).collect();
        return Err(InitError::UnknownKind(kind.to_owned(), kinds.join(", ")));
    };
    if !is_project_name(name) {
        return Err(InitError::BadName(name.to_owned()));
    }
    let id = id.map_or_else(|| format!("local.{name}"), str::to_owned);
    if !is_plugin_id(&id) {
        return Err(InitError::BadId(id));
    }
    let publisher = id.split_once('.').map_or("", |(p, _)| p).to_owned();
    let name_snake = name.replace('-', "_");
    let fill = |pattern: &str| {
        pattern
            .replace("{id}", &id)
            .replace("{name_snake}", &name_snake)
            .replace("{name}", name)
            .replace("{publisher}", &publisher)
    };
    let mut map: Vec<(String, String)> = t
        .replace
        .iter()
        .map(|(k, v)| (k.clone(), fill(v)))
        .collect();
    map.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let prefix = format!("templates/{}/", t.dir);
    let mut files = Vec::new();
    for (path, bytes) in embedded::FILES {
        let Some(rel) = path.strip_prefix(&prefix) else {
            continue;
        };
        if rel == TEMPLATE_FILE {
            continue;
        }
        let contents = match std::str::from_utf8(bytes) {
            Ok(s) => replace_all(s, &map).into_bytes(),
            Err(_) => bytes.to_vec(),
        };
        files.push(GeneratedFile {
            path: rel.to_owned(),
            contents,
            executable: rel.ends_with(".sh"),
        });
    }
    files.push(GeneratedFile {
        path: "AGENTS.md".into(),
        contents: agents_md(t, &id, name, &fill).into_bytes(),
        executable: false,
    });
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn agents_md(t: &Template, id: &str, name: &str, fill: &dyn Fn(&str) -> String) -> String {
    let mut needs = String::new();
    for n in &t.needs {
        needs.push_str(&format!("- {n}\n"));
    }
    needs.push_str("- The `kumikit` command.\n");
    let mut check = String::new();
    let mut add = String::new();
    let mut logs = String::new();
    let mut reload = String::new();
    for p in &t.packages {
        let pid = fill(&p.id);
        check.push_str(&format!("kumikit plugin check {}\n", p.dir));
        add.push_str(&format!("kumikit plugin add {} --replace\n", p.dir));
        match p.side {
            Side::Core => logs.push_str(&format!("kumikit plugin logs {pid}\n")),
            Side::Ui => reload.push_str(&format!("`{pid}`, ")),
        }
    }
    let reload = if reload.is_empty() {
        String::new()
    } else {
        format!(
            "\nA UI plugin ({}) goes to this computer's app, not the core: after `add`, \
             press **Reload** on it in the app's plugin manager (or run **Reload local UI \
             plugins** from the palette) to load the new files.\n",
            reload.trim_end_matches(", ")
        )
    };
    let logs = if logs.is_empty() {
        "UI plugins log to the app's developer console.\n".to_owned()
    } else {
        format!(
            "A core plugin's recent log lines (its `log` calls, permission denials and \
             failures) come from the running core:\n\n```sh\n{logs}```\n"
        )
    };
    let local = if id.starts_with("local.") {
        "The id uses the `local` publisher: it needs no signing key and is for this \
         computer only; no registry accepts it. To publish, change the publisher in every \
         `plugin.toml` (and wherever the id appears) to your own, then follow \
         `kumikit plugin docs publish`.\n"
    } else {
        "To publish, follow `kumikit plugin docs publish`.\n"
    };
    let body = text("docs/plugin-authoring/project-agents.md").unwrap_or_default();
    render(
        body,
        &[
            ("id", id),
            ("name", name),
            ("kind", &t.kind),
            ("summary", &t.summary),
            ("needs", needs.trim_end()),
            ("check", check.trim_end()),
            ("add", add.trim_end()),
            ("reload", reload.trim_end()),
            ("logs", logs.trim_end()),
            ("local", local.trim_end()),
        ],
    )
}

/// A standard agent skill (`SKILL.md`) that points an agent at `kumikit plugin docs`; it
/// is exported only when the user asks (`kumikit plugin skill`).
pub fn skill_md() -> String {
    let body = text("docs/plugin-authoring/skill.md").unwrap_or_default();
    let mut kinds = String::new();
    for t in templates() {
        kinds.push_str(&format!("- `{}`: {}\n", t.kind, t.summary));
    }
    render(
        body,
        &[
            ("topics", index().trim_end()),
            ("templates", kinds.trim_end()),
        ],
    )
}

#[cfg(test)]
mod tests;
