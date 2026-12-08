//! `kumikit plugin init | docs | skill | registry-entry`: making plugins
//! (`docs/spec/10-distribution.md#authoring`, ADR 0049). They read the guides and templates
//! embedded by `kumikit-authoring`, and local files; none talks to a core or the network.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use kumikit_plugin_host::package;
use kumikit_registry::index::{PluginFile, PublisherFile};
use sha2::{Digest, Sha256};

use super::Out;

/// `kumikit plugin init <kind> <name> [--id <publisher>.<name>] [--dir <dir>]`: writes a new
/// project from a template into `dir` (default `./<name>`), which must not exist or be
/// empty.
pub fn init(
    kind: &str,
    name: &str,
    id: Option<&str>,
    dir: Option<&Path>,
    out: &mut dyn Out,
) -> Result<()> {
    let files = kumikit_authoring::generate(kind, name, id).map_err(|e| anyhow!("{e}"))?;
    let dir = dir.map_or_else(|| PathBuf::from(name), Path::to_path_buf);
    if dir.exists()
        && std::fs::read_dir(&dir)
            .with_context(|| format!("cannot read {}", dir.display()))?
            .next()
            .is_some()
    {
        bail!("{} exists and is not empty", dir.display());
    }
    for f in &files {
        let path = dir.join(&f.path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        std::fs::write(&path, &f.contents)
            .with_context(|| format!("cannot write {}", path.display()))?;
        #[cfg(unix)]
        if f.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    let id = id.map_or_else(|| format!("local.{name}"), str::to_owned);
    out.line(&format!(
        "Made {} from the {kind} template, plugin id {id}.",
        dir.display()
    ));
    out.line(&format!(
        "Next: read {} for the build, check, install and logs commands.",
        dir.join("AGENTS.md").display()
    ));
    if id.starts_with("local.") {
        out.line(
            "`local.` ids are for this computer only; use --id <publisher>.<name> to publish.",
        );
    }
    Ok(())
}

/// `kumikit plugin docs [topic]`: a guide, or the list of topics.
pub fn docs(topic: Option<&str>, out: &mut dyn Out) -> Result<()> {
    match topic {
        None => {
            out.line("Guides for writing Kumikit plugins: kumikit plugin docs <topic>");
            out.line("");
            for line in kumikit_authoring::index().lines() {
                out.line(line);
            }
        }
        Some(t) => match kumikit_authoring::topic(t) {
            Some(text) => {
                for line in text.trim_end().lines() {
                    out.line(line);
                }
            }
            None => bail!("no topic `{t}`; `kumikit plugin docs` lists them"),
        },
    }
    Ok(())
}

/// `kumikit plugin skill [--out <dir>] [--force]`: prints the agent skill, or writes it to
/// `<dir>/kumikit-plugins/SKILL.md` (refusing to overwrite without `--force`).
pub fn skill(dir: Option<&Path>, force: bool, out: &mut dyn Out) -> Result<()> {
    let text = kumikit_authoring::skill_md();
    let Some(dir) = dir else {
        for line in text.trim_end().lines() {
            out.line(line);
        }
        return Ok(());
    };
    let folder = dir.join("kumikit-plugins");
    let file = folder.join("SKILL.md");
    if file.exists() && !force {
        bail!("{} exists; --force replaces it", file.display());
    }
    std::fs::create_dir_all(&folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
    out.line(&format!("Wrote {}", file.display()));
    Ok(())
}

/// What `registry-entry` is told besides the package.
#[derive(Debug, Clone, Default)]
pub struct EntryOptions {
    /// Where the package will be downloaded from.
    pub url: String,
    /// The registry checkout to write into.
    pub registry: PathBuf,
    /// GitHub logins that may change the publisher's files.
    pub github: Vec<String>,
    /// The publisher's display name, for a new publisher file.
    pub publisher_name: Option<String>,
    /// Mark the publisher `early` (the official registry before 1.0).
    pub early: bool,
}

fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    let host = host
        .strip_prefix("[::1]")
        .map(|_| "[::1]")
        .unwrap_or_else(|| host.split(':').next().unwrap_or_default());
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(
            toml::from_str(&text).with_context(|| format!("{}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(anyhow!("cannot read {}: {e}", path.display())),
    }
}

/// `kumikit plugin registry-entry <file.kkp> --url <url>`: writes, or adds a version to,
/// `publishers/<publisher>.toml` and `plugins/<publisher>/<name>.toml` in a registry
/// checkout, from a signed package, and checks them as the registry does.
pub fn registry_entry(file: &Path, opts: &EntryOptions, out: &mut dyn Out) -> Result<()> {
    if !(opts.url.starts_with("https://") || is_loopback_http(&opts.url)) {
        bail!("--url must be an https URL (or http on a loopback host, for a test registry)");
    }
    let bytes = std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let work = tempfile::tempdir()?;
    let unpacked = work.path().join("p");
    std::fs::create_dir(&unpacked)?;
    package::unpack(file, &unpacked).map_err(|e| anyhow!("{}: {e}", file.display()))?;
    let facts =
        kumikit_registry_tool::facts(&unpacked).map_err(|e| anyhow!("{}: {e}", file.display()))?;
    let Some(key) = facts.key.as_ref().map(ToString::to_string) else {
        bail!(
            "{} is not signed; a registry needs a signed package (kumikit plugin sign <file> --key <key file>)",
            file.display()
        );
    };
    let (publisher, name) = facts
        .id
        .split_once('.')
        .ok_or_else(|| anyhow!("`{}` is not a plugin id", facts.id))?;
    if ["local", "test"].contains(&publisher) {
        bail!("`{publisher}.` ids cannot be published; change the id to <your publisher>.{name}");
    }
    #[derive(serde::Deserialize)]
    struct Meta {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        repository: Option<String>,
        #[serde(default)]
        license: Option<String>,
    }
    let meta: Meta = toml::from_str(&std::fs::read_to_string(unpacked.join("plugin.toml"))?)?;

    let pub_rel = format!("publishers/{publisher}.toml");
    let plugin_rel = format!("plugins/{publisher}/{name}.toml");
    let root = &opts.registry;
    let publisher_file = match read_toml::<PublisherFile>(&root.join(&pub_rel))? {
        Some(mut p) => {
            if p.key != key {
                bail!(
                    "{pub_rel} has key {}, but the package is signed by {key}; the registry refuses a changed key",
                    p.key
                );
            }
            for login in &opts.github {
                if !p.github.contains(login) {
                    p.github.push(login.clone());
                }
            }
            p.early |= opts.early;
            p
        }
        None => PublisherFile {
            name: opts
                .publisher_name
                .clone()
                .unwrap_or_else(|| publisher.to_owned()),
            key: key.clone(),
            github: opts.github.clone(),
            early: opts.early,
        },
    };
    let version = kumikit_registry_tool::version_entry(&facts, &opts.url, &sha256);
    let plugin_file = match read_toml::<PluginFile>(&root.join(&plugin_rel))? {
        Some(mut p) => {
            if p.versions.iter().any(|v| v.version == facts.version) {
                bail!(
                    "{plugin_rel} already has version {}; a published version never changes, so publish a new one",
                    facts.version
                );
            }
            if p.kind != facts.kind {
                bail!(
                    "{plugin_rel} has kind {:?}, the package {:?}",
                    p.kind,
                    facts.kind
                );
            }
            p.versions.push(version);
            p
        }
        None => PluginFile {
            id: facts.id.clone(),
            name: meta.name,
            description: meta.description,
            repository: meta.repository,
            license: meta.license,
            kind: facts.kind.clone(),
            versions: vec![version],
        },
    };
    let publisher_text = toml::to_string(&publisher_file)?;
    let plugin_text = toml::to_string(&plugin_file)?;

    // Check the two files as the registry reads them before writing anything.
    let check = work.path().join("registry");
    for (rel, text) in [(&pub_rel, &publisher_text), (&plugin_rel, &plugin_text)] {
        let path = check.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
    }
    let mut errors = Vec::new();
    let reg = kumikit_registry_tool::load(&check, &mut errors);
    if !errors.is_empty() || !reg.plugins.contains_key(&facts.id) {
        bail!(
            "the entry does not pass the registry's checks: {}",
            errors.join("; ")
        );
    }

    for (rel, text) in [(&pub_rel, &publisher_text), (&plugin_rel, &plugin_text)] {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
        out.line(&format!("Wrote {}", path.display()));
    }
    out.line(&format!(
        "{} {} signed by {key}, sha256 {sha256}.",
        facts.id, facts.version
    ));
    if publisher_file.github.is_empty() {
        out.line(
            "No GitHub login in the publisher file: the registry accepts pull requests only from listed logins (--github <login>).",
        );
    }
    if !publisher_file.early {
        out.line(
            "The official registry accepts only `early` publishers until Kumikit 1.0 (--early).",
        );
    }
    out.line("Next: upload the package to the URL, then open a pull request on the registry with these files.");
    Ok(())
}
