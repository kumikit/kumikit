//! The structure of UI plugin manifests (`docs/spec/07-ui-plugins.md#manifest`),
//! checked where packages are installed or published: the desktop shell's client plugin
//! store, `kumikit plugin pack` and the registry checker. The UI kernel checks the
//! contents (slot names) when it loads a plugin.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The UI SDK version this Kumikit provides; manifests' `api` ranges must accept it.
pub const UI_SDK_VERSION: &str = "0.1.16";

/// Slots a sandboxed panel may contribute to (07-ui-plugins, Level 2), including the
/// declarative buttons that open a frame of it (UI SDK 0.1.9).
pub const PANEL_SLOTS: &[&str] = &[
    "sidebar.section",
    "inspector.tab",
    "view",
    "settings.page",
    "composer.button",
    "statusbar.button",
];

/// The manifest file name.
pub const MANIFEST: &str = "plugin.toml";

// Fields are declared so unknown ones are refused; the UI kernel reads most of them.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    repository: Option<String>,
    kind: Vec<String>,
    api: String,
    #[serde(default)]
    ui: Option<UiSection>,
    #[serde(default)]
    requires: Option<Requires>,
    #[serde(default)]
    contributes: Option<Contributes>,
}

// Fields are declared so unknown ones are refused; the UI kernel reads most of them.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UiSection {
    entry: String,
    #[serde(default = "inline")]
    isolation: String,
    /// Hosts a sandboxed panel may contact (`https` only).
    #[serde(default)]
    network: Vec<String>,
    /// Shows web pages in native child webviews (`ctx.ui.webview`, ADR 0042).
    #[serde(default)]
    webview: bool,
    /// Opens ports on a core's machine (`ctx.ui.openPort`, ADR 0042).
    #[serde(default)]
    ports: bool,
    /// Reads and controls the pages in its webviews (`WebviewHandle.inspect` and the
    /// rest, ADR 0051); needs `webview`.
    #[serde(default)]
    automate: bool,
}

fn inline() -> String {
    "inline".into()
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Requires {
    #[serde(default)]
    core: Vec<String>,
    /// Contract ids this UI plugin reads topics from and calls methods on (ADR 0052).
    #[serde(default)]
    uses: Vec<String>,
}

// Fields are declared so unknown ones are refused; the UI kernel reads most of them.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contributes {
    #[serde(default)]
    slots: Vec<toml::Value>,
    #[serde(default)]
    commands: Vec<toml::Value>,
    #[serde(default)]
    settings: Option<String>,
    /// Agent tools the plugin serves with `ctx.tools.handle` (ADR 0051).
    #[serde(default)]
    tools: Vec<Tool>,
}

/// An agent tool of a UI plugin: the same fields as a core plugin's.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    #[serde(default)]
    title: Option<String>,
    description: String,
    input: String,
    #[serde(default)]
    effect: Option<String>,
}

/// A tool name: `[a-z0-9_]`, 1 to 32 characters (as for core plugins).
fn valid_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn valid_id(id: &str) -> bool {
    let mut parts = id.split('.');
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && !s.ends_with('-')
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

/// Whether `id` is a valid contract id: `<publisher>.<name>@<major>`, at most 64 bytes.
pub fn valid_contract_id(id: &str) -> bool {
    if id.len() > 64 {
        return false;
    }
    let Some((base, major)) = id.split_once('@') else {
        return false;
    };
    valid_id(base)
        && !major.is_empty()
        && !major.starts_with('0')
        && major.bytes().all(|b| b.is_ascii_digit())
        && major.parse::<u32>().is_ok_and(|n| n >= 1)
}

/// A path inside the package that stays inside it.
fn inside(root: &Path, rel: &str, what: &str, problems: &mut Vec<String>) -> Option<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        problems.push(format!(
            "{what} `{rel}` must be a relative path inside the package"
        ));
        return None;
    }
    let full = root.join(p);
    if !full.is_file() {
        problems.push(format!("{what} `{rel}` is missing from the package"));
        return None;
    }
    Some(full)
}

/// Reads and checks the manifest in an unpacked plugin directory. Every problem is
/// reported at once, joined with `; `.
pub fn check(dir: &Path) -> Result<(String, String, serde_json::Value), String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|_| format!("the package has no {MANIFEST}"))?;
    let value: toml::Value =
        toml::from_str(&text).map_err(|e| format!("{MANIFEST} is not valid TOML: {e}"))?;
    let m: Manifest = value
        .clone()
        .try_into()
        .map_err(|e| format!("{MANIFEST}: {e}"))?;
    let mut problems = Vec::new();
    if !valid_id(&m.id) {
        problems.push(format!(
            "id `{}` must be <publisher>.<name> in lowercase letters, digits and dashes",
            m.id
        ));
    }
    if m.name.trim().is_empty() {
        problems.push("name must not be empty".into());
    }
    if semver::Version::parse(&m.version).is_err() {
        problems.push(format!("version `{}` is not a semver version", m.version));
    }
    match semver::VersionReq::parse(&m.api) {
        Ok(req) => {
            let sdk = semver::Version::parse(UI_SDK_VERSION).map_err(|e| e.to_string())?;
            if !req.matches(&sdk) {
                problems.push(format!(
                    "api `{}` does not accept the UI SDK {UI_SDK_VERSION} this app provides",
                    m.api
                ));
            }
        }
        Err(_) => problems.push(format!("api `{}` is not a version range", m.api)),
    }
    let is_ui = match m.kind.as_slice() {
        [k] if k == "ui" => true,
        [k] if k == "theme" => {
            problems.push(
                "themes are plain .json files, not plugins; add them in Settings -> Appearance"
                    .into(),
            );
            false
        }
        _ => {
            if m.kind.iter().any(|k| k != "ui") {
                problems
                    .push("this is a core plugin; install it on a core from Manage plugins".into());
            } else {
                problems.push("kind must be [\"ui\"]".into());
            }
            false
        }
    };
    if is_ui {
        match &m.ui {
            None => problems.push("a UI plugin needs a [ui] section with an entry".into()),
            Some(ui) => {
                inside(dir, &ui.entry, "the entry", &mut problems);
                match ui.isolation.as_str() {
                    "inline" => {
                        if !ui.network.is_empty() {
                            problems.push(
                                "[ui] network is only for sandboxed panels (isolation = \"iframe\")"
                                    .into(),
                            );
                        }
                    }
                    "iframe" => {
                        if !ui.entry.ends_with(".html") {
                            problems.push("a sandboxed panel's entry must be an .html file".into());
                        }
                        for host in &ui.network {
                            if !crate::valid_network_host(host) {
                                problems.push(format!(
                                    "[ui] network: `{host}` is not a host name (write it like api.example.com)"
                                ));
                            }
                        }
                    }
                    other => problems.push(format!("isolation `{other}` is not known")),
                }
            }
        }
    }
    let iframe = m.ui.as_ref().is_some_and(|u| u.isolation == "iframe");
    if iframe && let Some(c) = &m.contributes {
        for entry in &c.slots {
            let slot = entry
                .get("slot")
                .and_then(toml::Value::as_str)
                .unwrap_or_default();
            if !PANEL_SLOTS.contains(&slot) {
                problems.push(format!(
                    "a sandboxed panel cannot contribute to `{slot}`; it can use {}",
                    PANEL_SLOTS.join(", ")
                ));
            }
            // A button's icon is a file of the package (an SVG the UI kernel draws).
            if let Some(icon) = entry.get("icon").and_then(toml::Value::as_str) {
                if icon.ends_with(".svg") {
                    inside(dir, icon, "the icon", &mut problems);
                } else {
                    problems.push(format!("the icon `{icon}` must be an .svg file"));
                }
            }
        }
    }
    if let Some(c) = &m.contributes
        && let Some(s) = &c.settings
    {
        inside(dir, s, "the settings schema", &mut problems);
    }
    if let Some(ui) = &m.ui {
        if ui.automate && !ui.webview {
            problems.push("[ui] automate needs webview = true".into());
        }
        if iframe && ui.automate {
            problems.push("[ui] automate is only for inline plugins".into());
        }
    }
    if let Some(req) = &m.requires {
        let mut seen = std::collections::BTreeSet::new();
        for c in &req.uses {
            if !valid_contract_id(c) {
                problems.push(format!(
                    "[requires] uses `{c}` must be `<publisher>.<name>@<major>`"
                ));
            } else if !seen.insert(c.as_str()) {
                problems.push(format!("[requires] uses `{c}` appears twice"));
            }
        }
    }
    if let Some(c) = &m.contributes {
        if iframe && !c.tools.is_empty() {
            problems.push("agent tools are only for inline plugins (ctx.tools.handle)".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        for t in &c.tools {
            if !valid_tool_name(&t.name) {
                problems.push(format!(
                    "tool name `{}` is not valid ([a-z0-9_], at most 32)",
                    t.name
                ));
            }
            // The MCP name: the plugin id with `.` and `-` as `_`, `__`, the tool's name.
            if m.id.len() + 2 + t.name.len() > 64 {
                problems.push(format!(
                    "tool `{}`: its MCP name is longer than 64 characters",
                    t.name
                ));
            }
            if !seen.insert(t.name.as_str()) {
                problems.push(format!("tool `{}` appears twice", t.name));
            }
            if t.description.trim().is_empty() {
                problems.push(format!("tool `{}` needs a description", t.name));
            }
            if let Some(e) = &t.effect
                && e != "read"
                && e != "write"
            {
                problems.push(format!(
                    "tool `{}`: effect must be \"read\" or \"write\"",
                    t.name
                ));
            }
            if let Some(path) = inside(dir, &t.input, "the tool input schema", &mut problems) {
                let schema = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
                if !schema.is_some_and(|s| s.is_object()) {
                    problems.push(format!(
                        "tool `{}`: the input schema `{}` is not a JSON object",
                        t.name, t.input
                    ));
                }
            }
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let json = serde_json::to_value(&value).map_err(|e| e.to_string())?;
    Ok((m.id, m.version, json))
}

/// For a sandboxed panel (`isolation = "iframe"`), the hosts it may contact; `None` for
/// any other plugin, or a manifest that cannot be read.
pub fn panel_network(dir: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let manifest: Manifest = toml::from_str(&text).ok()?;
    let ui = manifest.ui?;
    (ui.isolation == "iframe").then_some(ui.network)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The UI SDK package and this constant move together: a bump of one without the
    /// other makes the app refuse plugins that declare the SDK they were built for.
    #[test]
    fn ui_sdk_version_matches_the_sdk_package() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sdk/package.json");
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let package: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            package["version"].as_str(),
            Some(UI_SDK_VERSION),
            "bump UI_SDK_VERSION together with web/sdk/package.json"
        );
    }

    fn package(manifest: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MANIFEST), manifest).unwrap();
        std::fs::write(dir.path().join("index.js"), "export default {}").unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    const HEAD: &str = "id = \"acme.browser\"\nname = \"Browser\"\nversion = \"0.1.0\"\nkind = [\"ui\"]\napi = \"^0.1.15\"\n";

    #[test]
    fn automate_needs_webview_and_tools_need_a_schema() {
        let ok = format!(
            "{HEAD}[ui]\nentry = \"index.js\"\nwebview = true\nautomate = true\n\n[[contributes.tools]]\nname = \"read\"\ndescription = \"Reads the page\"\ninput = \"tools/read.json\"\neffect = \"read\"\n"
        );
        let dir = package(&ok, &[("tools/read.json", "{\"type\":\"object\"}")]);
        check(dir.path()).unwrap();

        let no_webview = format!("{HEAD}[ui]\nentry = \"index.js\"\nautomate = true\n");
        let dir = package(&no_webview, &[]);
        assert!(
            check(dir.path())
                .unwrap_err()
                .contains("automate needs webview")
        );

        let bad = format!(
            "{HEAD}[ui]\nentry = \"index.js\"\n\n[[contributes.tools]]\nname = \"Read\"\ndescription = \"\"\ninput = \"tools/read.json\"\neffect = \"maybe\"\n"
        );
        let dir = package(&bad, &[("tools/read.json", "[]")]);
        let err = check(dir.path()).unwrap_err();
        for want in [
            "tool name `Read` is not valid",
            "needs a description",
            "effect must be",
            "is not a JSON object",
        ] {
            assert!(err.contains(want), "{want}: {err}");
        }

        let panel = format!(
            "{HEAD}[ui]\nentry = \"index.html\"\nisolation = \"iframe\"\n\n[[contributes.tools]]\nname = \"read\"\ndescription = \"Reads\"\ninput = \"tools/read.json\"\n"
        );
        let dir = package(&panel, &[("index.html", "<p>"), ("tools/read.json", "{}")]);
        assert!(
            check(dir.path())
                .unwrap_err()
                .contains("only for inline plugins")
        );
    }
}
