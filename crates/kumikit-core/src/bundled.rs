//! Preinstalling bundled core plugins (`kumikit serve --bundled-plugins <dir>`,
//! `docs/spec/10-distribution.md#bundled-core-plugins`). Names no plugin: the directory
//! decides what is seeded.

use std::path::{Path, PathBuf};

use kumikit_kernel::grants::{FilesGrant, Grants};
use kumikit_kernel::plugins::{PluginSource, PluginState};
use kumikit_plugin_host::lifecycle::PluginHost;
use kumikit_plugin_host::manager::PluginView;
use kumikit_plugin_host::manifest::Manifest;

/// Client operations that only act on Kumikit's own threads and workspaces, so a bundled
/// plugin asking for nothing else is enabled by default (ADR 0038). `approvals.respond` is
/// left out on purpose: answering approvals would let a plugin approve an agent's actions.
const INTERNAL_CLIENT_OPS: &[&str] = &[
    "workspaces.list",
    "threads.read",
    "threads.create",
    "threads.send",
    "threads.steer",
    "threads.defer",
    "threads.queue",
    "threads.title.suggest",
    "threads.cancel",
];

/// Whether a bundled plugin's requested grants stay strictly inside Kumikit itself, so a
/// distribution enables it by default (`docs/spec/10-distribution.md`, ADR 0038). This is
/// an allow-list: the exhaustive destructuring makes a new kind of grant fail to compile
/// here until someone decides whether it is internal.
fn auto_enable_eligible(grants: &Grants) -> bool {
    let Grants {
        spawn,
        pty,
        network,
        files,
        secrets,
        tools,
        client,
        workspaces: _,
        schedules,
    } = grants;
    spawn.is_empty()
        && pty.is_empty()
        && network.is_empty()
        && *files == FilesGrant::None
        && secrets.is_empty()
        && !tools
        && !schedules
        && client
            .iter()
            .all(|op| INTERNAL_CLIENT_OPS.contains(&op.as_str()))
}

/// What happened to one bundled package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seeded {
    /// Installed and enabled (it requests no permissions).
    Enabled(String),
    /// Installed; it waits for the user to grant its permissions.
    Installed(String),
    /// The distribution's bundled copy replaced the installed bundled copy; enabled again
    /// with the same grant (`true`), or waiting for a grant because it asks for more (`false`).
    Updated(String, bool),
    /// Already up to date, or installed from a non-bundled source; left alone.
    Skipped(String),
    /// Could not be read or installed; logged.
    Failed(PathBuf, String),
}

/// Seeds every `.kkp` in `dir`. Packages are installed (or updated) in file-name order,
/// which is quick; then the new ones that may be enabled are enabled all at once, so
/// their components compile side by side and one plugin's compile (seconds in a debug
/// core) does not delay the others. Every install is done before any of these enables.
/// Outcomes are in file-name order. Problems with one package are logged and do not stop
/// the others.
pub async fn seed(host: PluginHost, dir: PathBuf) -> Vec<Seeded> {
    let mut files: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "kkp"))
            .collect(),
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "cannot read bundled plugins");
            return Vec::new();
        }
    };
    files.sort();
    let mut installed = Vec::new();
    for file in files {
        installed.push(match seed_one(&host, &file).await {
            Ok(o) => (file, o),
            Err(e) => {
                tracing::warn!(package = %file.display(), error = %e, "cannot seed a bundled plugin");
                (file.clone(), Step::Done(Seeded::Failed(file, e)))
            }
        });
    }
    let enables = installed.into_iter().map(|(file, step)| {
        let host = host.clone();
        async move {
            match step {
                Step::Done(seeded) => seeded,
                Step::Enable(id, grants) => match host.enable(&id, &grants).await {
                    Ok(_) => {
                        tracing::info!(plugin = %id, "seeded and enabled a bundled plugin");
                        Seeded::Enabled(id)
                    }
                    Err(e) => {
                        tracing::warn!(package = %file.display(), error = %e, "cannot enable a bundled plugin");
                        Seeded::Failed(file, e.to_string())
                    }
                },
            }
        }
    });
    futures_util::future::join_all(enables).await
}

/// What is left to do for one package after its install.
enum Step {
    /// Nothing.
    Done(Seeded),
    /// Enable it with these grants.
    Enable(String, Grants),
}

async fn seed_one(host: &PluginHost, file: &Path) -> Result<Step, String> {
    let (manifest, sha256) = {
        let file = file.to_owned();
        tokio::task::spawn_blocking(move || -> Result<(Manifest, String), String> {
            let manifest = crate::plugins::peek_manifest(&file)?;
            let sha256 = kumikit_plugin_host::package::sha256_file(&file)
                .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
            Ok((manifest, sha256))
        })
        .await
        .map_err(|e| e.to_string())??
    };
    let kernel = host.manager().kernel().clone();
    let id = manifest.id.clone();
    if let Ok(view) = host.manager().get(&id) {
        if view.record.source != PluginSource::Bundled {
            // Installed by the user from a file or registry: theirs to manage.
            kernel
                .plugin_mark_seeded(&id, &manifest.version)
                .await
                .map_err(|e| e.to_string())?;
            return Ok(Step::Done(Seeded::Skipped(id)));
        }
        let differs = view.record.version != manifest.version
            || view.record.sha256 != sha256
            || view.error.is_some();
        return if differs {
            update(host, file, &manifest, &view).await.map(Step::Done)
        } else {
            Ok(Step::Done(Seeded::Skipped(id)))
        };
    }
    // Not installed (first run or previously removed): install the bundled copy.
    let view = host
        .install(file, PluginSource::Bundled)
        .await
        .map_err(|e| e.to_string())?;
    kernel
        .plugin_mark_seeded(&id, &manifest.version)
        .await
        .map_err(|e| e.to_string())?;
    let requested = view.requested();
    if auto_enable_eligible(&requested) {
        Ok(Step::Enable(id, requested))
    } else {
        tracing::info!(plugin = %id, "seeded a bundled plugin; it waits for a grant");
        Ok(Step::Done(Seeded::Installed(id)))
    }
}

/// Replaces the bundled copy with the distribution's bundled package
/// (`docs/spec/10-distribution.md#bundled-core-plugins`): internal-only eligible plugins
/// keep or receive their grant (staying disabled only if the user disabled them); any
/// other keeps its grant when the new version asks for no more, or waits for the user.
async fn update(
    host: &PluginHost,
    file: &Path,
    manifest: &Manifest,
    view: &PluginView,
) -> Result<Seeded, String> {
    let id = manifest.id.clone();
    let requested_grants = manifest.permissions.to_grants();
    let eligible = auto_enable_eligible(&requested_grants);
    let was_installed = view.record.state == PluginState::Installed;
    let requested = manifest.requested();
    let widens =
        kumikit_registry::resolve::widens(&crate::registry::current_permissions(view), &requested);
    let grant = if eligible {
        Some(requested_grants.clone())
    } else {
        match (&view.record.granted, widens) {
            (Some(_), false) => Some(requested_grants.clone()),
            _ => None,
        }
    };
    let kept = grant.is_some();
    host.update(&id, file, PluginSource::Bundled, None, grant)
        .await
        .map_err(|e| e.to_string())?;
    if eligible && was_installed {
        host.enable(&id, &requested_grants)
            .await
            .map_err(|e| e.to_string())?;
    }
    host.manager()
        .kernel()
        .plugin_mark_seeded(&id, &manifest.version)
        .await
        .map_err(|e| e.to_string())?;
    if kept {
        tracing::info!(plugin = %id, version = %manifest.version, "updated a bundled plugin");
    } else {
        tracing::info!(plugin = %id, version = %manifest.version, "updated a bundled plugin; it waits for a grant");
    }
    Ok(Seeded::Updated(id, kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_client(ops: &[&str]) -> Grants {
        Grants {
            client: ops.iter().map(|op| (*op).to_owned()).collect(),
            ..Grants::default()
        }
    }

    #[test]
    fn internal_thread_operations_are_eligible() {
        assert!(auto_enable_eligible(&Grants::default()));
        assert!(auto_enable_eligible(&with_client(&[
            "workspaces.list",
            "threads.read",
            "threads.create",
            "threads.send",
        ])));
    }

    #[test]
    fn anything_outside_the_allow_list_waits_for_the_user() {
        assert!(!auto_enable_eligible(&with_client(&["approvals.respond"])));
        // An operation the list doesn't know yet is not eligible by default.
        assert!(!auto_enable_eligible(&with_client(&[
            "threads.read",
            "threads.unknown"
        ])));
        let mut g = Grants::default();
        g.spawn.insert("git".into());
        assert!(!auto_enable_eligible(&g));
        let mut g = Grants::default();
        g.pty.insert("$SHELL".into());
        assert!(!auto_enable_eligible(&g));
        let mut g = Grants::default();
        g.network.insert("example.com".into());
        assert!(!auto_enable_eligible(&g));
        let mut g = Grants::default();
        g.secrets.insert("token".into());
        assert!(!auto_enable_eligible(&g));
        assert!(!auto_enable_eligible(&Grants {
            files: FilesGrant::ReadWorkspace,
            ..Grants::default()
        }));
        assert!(!auto_enable_eligible(&Grants {
            tools: true,
            ..Grants::default()
        }));
        assert!(!auto_enable_eligible(&Grants {
            schedules: true,
            ..Grants::default()
        }));
    }
}
