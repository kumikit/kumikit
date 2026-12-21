//! The `kumikit` binary.

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use kumikit_core::paths::{self, Platform};
use kumikit_core::serve::{Exit, Ready, RemoteOptions, ServeOptions, serve};
use kumikit_core::{cli, transport};

/// Kumikit core: a headless server for working with coding agents.
#[derive(Debug, Parser)]
#[command(name = "kumikit", version = kumikit_core::VERSION)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the core on the local socket (named pipe on Windows).
    Serve {
        /// Socket path (Linux, macOS) or pipe name (Windows). Default: per platform.
        #[arg(long)]
        socket: Option<String>,
        /// Data directory. Default: per platform.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// Keep the bundled .kkp files in this directory installed and up to date;
        /// plugins that request no permissions are also enabled. When omitted, `kumikit
        /// serve` checks `<exe dir>/core-plugins` and `<exe dir>/../share/kumikit/core-plugins`.
        #[arg(long)]
        bundled_plugins: Option<PathBuf>,
        /// Disable automatic discovery of bundled core plugins next to the `kumikit` binary.
        #[arg(long, conflicts_with = "bundled_plugins")]
        no_bundled_plugins: bool,
        /// Turn on remote access for this run: listen for paired clients on
        /// host[:port] (default port 7463), for example 0.0.0.0 for every interface.
        #[arg(long, value_name = "HOST[:PORT]")]
        listen: Option<String>,
        /// PEM certificate to use instead of the generated one (needs --tls-key).
        #[arg(long, requires_all = ["tls_key", "listen"])]
        tls_cert: Option<PathBuf>,
        /// PEM private key of --tls-cert.
        #[arg(long, requires_all = ["tls_cert", "listen"])]
        tls_key: Option<PathBuf>,
        /// Serve the browser client from this directory on the remote port (needs --listen).
        #[arg(long, requires = "listen", value_name = "DIR")]
        web: Option<PathBuf>,
        /// Exit cleanly once all clients disconnect for this grace period (in milliseconds)
        /// and no agent turns or ready queued messages remain. Used by the desktop app;
        /// incompatible with --listen.
        #[arg(long, value_name = "MS", conflicts_with = "listen")]
        exit_when_idle_ms: Option<u64>,
        /// Never replace this binary through `core.update.apply`: the core is updated
        /// together with the app that bundles it.
        #[arg(long)]
        no_self_update: bool,
        /// Test only: milliseconds to authenticate a remote connection.
        #[arg(long, hide = true)]
        pre_auth_ms: Option<u64>,
        /// Test only: milliseconds between keepalive pings.
        #[arg(long, hide = true)]
        keepalive_ping_ms: Option<u64>,
        /// Test only: milliseconds of silence before a remote client is dropped.
        #[arg(long, hide = true)]
        keepalive_idle_ms: Option<u64>,
    },
    /// Show a one-time code to pair a device with this core (needs a running core
    /// started with --listen).
    Pair {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long)]
        socket: Option<String>,
        /// Print the code, expiry, fingerprint and address as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check a theme before publishing it.
    Theme {
        #[command(subcommand)]
        action: ThemeAction,
    },
    /// List or revoke paired devices.
    Devices {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long, global = true)]
        socket: Option<String>,
        /// The core's data directory, used when no core is running. Default: per platform.
        #[arg(long, global = true)]
        data_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: DevicesAction,
    },
    /// Copy JSON-RPC lines between stdin/stdout and the core on this machine (what clients
    /// run to reach a core, locally and over SSH).
    Bridge {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long)]
        socket: Option<String>,
        /// The core's data directory, used when --start starts a core. Default: per platform.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// Start the core detached if none is running on this machine, then bridge to it.
        #[arg(long)]
        start: bool,
        /// With --start: the started core's --bundled-plugins.
        #[arg(long, requires = "start")]
        bundled_plugins: Option<PathBuf>,
        /// With --start: the started core's --exit-when-idle-ms.
        #[arg(long, value_name = "MS", requires = "start")]
        exit_when_idle_ms: Option<u64>,
        /// With --start: the started core's --no-self-update.
        #[arg(long, requires = "start")]
        no_self_update: bool,
    },
    /// Serve the tool gateway to an agent over stdin/stdout (agents start it; it needs
    /// KUMIKIT_MCP_TOKEN).
    Mcp {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long)]
        socket: Option<String>,
    },
    /// Check for or install a newer signed `kumikit` release.
    Update {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long)]
        socket: Option<String>,
        /// Only check whether a newer release is available; do not download or install.
        #[arg(long)]
        check: bool,
        /// Install without prompting interactively.
        #[arg(long)]
        yes: bool,
        /// If a local core has active agents, wait until all agents are idle before stopping
        /// it and installing the update.
        #[arg(long)]
        wait_idle: bool,
        /// Stop a running core even if agent turns are active.
        #[arg(long)]
        force: bool,
        /// Release channel to update from: `stable` or `nightly`. Default: the channel of
        /// this build. Without --allow-downgrade, moving from nightly to stable waits until
        /// stable has a newer release.
        #[arg(long, value_parser = parse_channel)]
        channel: Option<kumikit_registry::release::ReleaseChannel>,
        /// With --channel stable on a nightly build: install the older stable release now,
        /// if it can read the core's data (a nightly may have upgraded it).
        #[arg(long)]
        allow_downgrade: bool,
        /// The core's data directory, checked before moving back. Default: per platform.
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Install a core on another machine over the system `ssh`: the release is downloaded
    /// and verified here, then streamed to `$HOME/.local/bin/kumikit` on the host.
    Remote {
        #[command(subcommand)]
        action: RemoteAction,
    },
    /// Manage core plugins (local .kkp files).
    Plugin {
        /// The core's socket (Linux, macOS) or pipe (Windows). Default: per platform.
        #[arg(long, global = true)]
        socket: Option<String>,
        /// The core's data directory, used when no core is running. Default: per platform.
        #[arg(long, global = true)]
        data_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: PluginAction,
    },
}

#[derive(Debug, Subcommand)]
enum RemoteAction {
    /// Show the host's (or WSL distribution's) OS, architecture and installed `kumikit` version.
    Probe {
        /// `user@host`, a host name, a Host from ~/.ssh/config, or (with `--wsl`) a WSL distribution name.
        destination: String,
        /// Target a WSL distribution directly through `wsl.exe` instead of `ssh`.
        #[arg(long)]
        wsl: bool,
        /// Print one JSON line (for clients).
        #[arg(long)]
        json: bool,
    },
    /// Install this version of `kumikit` (or --version) on the host (or WSL distribution) and start its core.
    Install {
        /// `user@host`, a host name, a Host from ~/.ssh/config, or (with `--wsl`) a WSL distribution name.
        destination: String,
        /// Target a WSL distribution directly through `wsl.exe` instead of `ssh`.
        #[arg(long)]
        wsl: bool,
        /// The release to install. Default: this `kumikit`'s version.
        #[arg(long)]
        version: Option<String>,
        /// The remote command that reaches a running core, to stop it before replacing
        /// it. Default: `<installed kumikit> bridge`.
        #[arg(long)]
        bridge_command: Option<String>,
        /// Stop a running remote core even if agents are working.
        #[arg(long)]
        force: bool,
        /// Wait until remote agents are idle instead of refusing.
        #[arg(long)]
        wait_idle: bool,
        /// Keep verified archives in this directory, to install on more hosts without
        /// downloading again.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
        /// Print one JSON line (for clients); progress goes to stderr.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DevicesAction {
    /// List paired devices.
    List,
    /// Unpair a device: its token stops working and its connections close.
    Revoke {
        /// Device id, from `kumikit devices list`.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum ThemeAction {
    /// Token values and WCAG AA contrast, as the app checks them on import.
    Check {
        /// A theme .json file or a directory of theme .json files.
        theme: PathBuf,
        /// Treat contrast warnings as errors.
        #[arg(long)]
        strict: bool,
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum RegistryAction {
    /// The registries, in the order ids are looked up.
    List,
    /// Add a registry by its index URL.
    Add {
        /// `https://…/index.json` (http:// only on this computer, or file:).
        url: String,
    },
    /// Remove a registry.
    Remove {
        /// Its index URL.
        url: String,
    },
}

#[derive(Debug, Subcommand)]
enum LockAction {
    /// Print the lockfile, or write it to a file.
    Export {
        /// Write it here.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Install what a lockfile lists and enable what was enabled.
    Import {
        /// The lockfile.
        file: PathBuf,
        /// Grant the permissions without asking.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PluginAction {
    /// Install a plugin by id from a registry, or a .kkp file or plugin folder; show its
    /// permissions and, if you agree, enable it. UI plugins go to this computer's app.
    Add {
        /// A plugin id (`acme.probe`, `acme.probe@0.2.0`), a .kkp file, or a folder with
        /// plugin.toml.
        target: String,
        /// Use this registry (an index URL) instead of the configured ones.
        #[arg(long, value_name = "URL")]
        registry: Option<String>,
        /// Replace a plugin installed earlier from a file or folder, even the same
        /// version; its data is kept, and it stays enabled unless it asks for more.
        #[arg(long, conflicts_with = "registry")]
        replace: bool,
        /// Grant the permissions without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Check a plugin folder for every problem pack and install would find.
    Check {
        /// Directory with plugin.toml and the files it names.
        dir: PathBuf,
    },
    /// Start a plugin project from a template, with an AGENTS.md for its loop.
    Init {
        /// provider-acp, core-rust, ui-panel or core-and-ui.
        kind: String,
        /// The project's name: its folder, crate and npm package (lowercase, digits, dashes).
        name: String,
        /// The plugin id. Default: local.<name>, for this computer only.
        #[arg(long, value_name = "PUBLISHER.NAME")]
        id: Option<String>,
        /// Where to write it. Default: ./<name>.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Print a guide to writing plugins, or the list of guides.
    Docs {
        /// The topic, for example overview, core-rust, ui-panel or manifest-core.
        topic: Option<String>,
    },
    /// Print the plugin guides as an agent skill (SKILL.md), or write it into a skills
    /// folder.
    Skill {
        /// Write <dir>/kumikit-plugins/SKILL.md instead of printing it.
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Replace an existing SKILL.md.
        #[arg(long, requires = "out")]
        force: bool,
    },
    /// Write a registry entry (publisher and plugin files) for a signed .kkp.
    RegistryEntry {
        /// The signed package.
        file: PathBuf,
        /// Where the package is downloaded from (https).
        #[arg(long)]
        url: String,
        /// The registry checkout to write into. Default: the current directory.
        #[arg(long, value_name = "DIR", default_value = ".")]
        out: PathBuf,
        /// A GitHub login that may change the publisher's files (repeatable).
        #[arg(long, value_name = "LOGIN")]
        github: Vec<String>,
        /// The publisher's display name, for a new publisher file.
        #[arg(long, value_name = "NAME")]
        publisher_name: Option<String>,
        /// Mark the publisher early (the official registry before 1.0).
        #[arg(long)]
        early: bool,
    },
    /// Show a plugin's recent log lines, kept in memory by the running core.
    Logs {
        /// Plugin id.
        id: String,
        /// Only the newest this many lines.
        #[arg(short = 'n', long)]
        lines: Option<u32>,
    },
    /// Search the registries for core plugins.
    Search {
        /// Words to look for in ids, names and descriptions.
        words: Vec<String>,
    },
    /// List the updates the registries offer and apply the ones you agree to.
    Update {
        /// Only this plugin.
        id: Option<String>,
        /// Apply updates that ask for no new permissions without asking.
        #[arg(long)]
        yes: bool,
        /// Also apply updates that ask for more permissions, granting them.
        #[arg(long)]
        allow_wider: bool,
    },
    /// List, add or remove plugin registries.
    Registry {
        #[command(subcommand)]
        action: RegistryAction,
    },
    /// Export or import the lockfile.
    Lock {
        #[command(subcommand)]
        action: LockAction,
    },
    /// List installed plugins.
    List,
    /// Remove a plugin.
    Remove {
        /// Plugin id.
        id: String,
        /// Also delete its data without asking.
        #[arg(long, conflicts_with = "keep_data")]
        yes: bool,
        /// Keep its data without asking.
        #[arg(long)]
        keep_data: bool,
    },
    /// Build a .kkp package from a plugin directory, signed with --key.
    Pack {
        /// Directory with plugin.toml and the files it names.
        dir: PathBuf,
        /// Output file. Default: <id>-<version>.kkp.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Sign with this private key file (or set KUMIKIT_SIGNING_KEY and pass --sign).
        #[arg(long, value_name = "FILE")]
        key: Option<PathBuf>,
        /// Sign with the key in KUMIKIT_SIGNING_KEY.
        #[arg(long, conflicts_with = "key")]
        sign: bool,
    },
    /// Make a publisher key pair; prints the public key.
    Keygen {
        /// Name of the key file in the keys directory.
        #[arg(long, default_value = "publisher")]
        name: String,
        /// Write the private key here instead.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Allow writing inside a git work tree.
        #[arg(long)]
        force: bool,
    },
    /// Sign a .kkp (replacing any signature) with a private key.
    Sign {
        /// The package; it is rewritten in place.
        file: PathBuf,
        /// Private key file; without it, KUMIKIT_SIGNING_KEY.
        #[arg(long, value_name = "FILE")]
        key: Option<PathBuf>,
    },
    /// Check a .kkp's signature and say who signed it.
    Verify {
        /// The package.
        file: PathBuf,
        /// Fail unless it is signed by this key (ed25519:…).
        #[arg(long, value_name = "KEY ID")]
        key: Option<String>,
    },
}

fn main() -> Result<()> {
    init_logging();
    let cli = Cli::parse();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    match cli.command {
        Command::Serve {
            socket,
            data_dir,
            bundled_plugins,
            no_bundled_plugins,
            listen,
            tls_cert,
            tls_key,
            web,
            exit_when_idle_ms,
            no_self_update,
            pre_auth_ms,
            keepalive_ping_ms,
            keepalive_idle_ms,
        } => {
            let bundled_plugins = if no_bundled_plugins {
                None
            } else {
                bundled_plugins.or_else(discover_bundled_plugins)
            };
            let remote = listen.map(|listen| {
                let mut limits = kumikit_core::remote::Limits::default();
                let ms = std::time::Duration::from_millis;
                if let Some(v) = pre_auth_ms {
                    limits.pre_auth = ms(v);
                }
                if let Some(v) = keepalive_ping_ms {
                    limits.ping = ms(v);
                }
                if let Some(v) = keepalive_idle_ms {
                    limits.idle = ms(v);
                }
                RemoteOptions {
                    listen,
                    certificate: tls_cert.zip(tls_key),
                    limits,
                    web,
                }
            });
            runtime.block_on(run_serve(
                socket,
                data_dir,
                bundled_plugins,
                remote,
                exit_when_idle_ms.map(std::time::Duration::from_millis),
                no_self_update,
            ))
        }
        Command::Plugin {
            socket,
            data_dir,
            action,
        } => runtime.block_on(run_plugin(socket, data_dir, action)),
        Command::Theme {
            action:
                ThemeAction::Check {
                    theme,
                    strict,
                    json,
                },
        } => {
            let report = kumikit_core::theme::check(&theme)?;
            if !kumikit_core::theme::print(&report, strict, json, &mut cli::Stdout) {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Pair { socket, json } => runtime
            .block_on(async { cli::pair(&target(socket, None)?, json, &mut cli::Stdout).await }),
        Command::Devices {
            socket,
            data_dir,
            action,
        } => runtime.block_on(async {
            let t = target(socket, data_dir)?;
            match action {
                DevicesAction::List => cli::devices_list(&t, &mut cli::Stdout).await,
                DevicesAction::Revoke { id } => {
                    cli::devices_revoke(&t, &id, &mut cli::Stdout).await
                }
            }
        }),
        Command::Bridge {
            socket,
            data_dir,
            start,
            bundled_plugins,
            exit_when_idle_ms,
            no_self_update,
        } => {
            let result = runtime.block_on(async {
                let options = start.then_some(cli::StartOptions {
                    bundled_plugins,
                    exit_when_idle_ms,
                    no_self_update,
                });
                cli::bridge(&target(socket, data_dir)?, options.as_ref()).await
            });
            // Stdin is read on a blocking thread that only returns with the next line or
            // the end of input. When the core closed the connection, waiting for it would
            // keep stdout open and the client would never see the connection end.
            runtime.shutdown_background();
            result
        }
        Command::Mcp { socket } => {
            runtime.block_on(async { cli::mcp(&target(socket, None)?).await })
        }
        Command::Remote { action } => runtime.block_on(async {
            use cli::remote::{Action, InstallOptions, command};
            match action {
                RemoteAction::Probe {
                    destination,
                    wsl,
                    json,
                } => command(&destination, Action::Probe, wsl, json).await,
                RemoteAction::Install {
                    destination,
                    wsl,
                    version,
                    bridge_command,
                    force,
                    wait_idle,
                    cache_dir,
                    json,
                } => {
                    let options = InstallOptions {
                        version,
                        bridge_command,
                        force,
                        wait_idle,
                        cache_dir,
                    };
                    command(&destination, Action::Install(options), wsl, json).await
                }
            }
        }),
        Command::Update {
            socket,
            check,
            yes,
            wait_idle,
            force,
            channel,
            allow_downgrade,
            data_dir,
        } => runtime.block_on(async {
            cli::self_update(
                &target(socket, data_dir)?,
                cli::UpdateOptions {
                    check,
                    yes,
                    wait_idle,
                    force,
                    channel,
                    allow_downgrade,
                },
                &mut cli::Stdout,
            )
            .await
        }),
    }
}

/// Parses `--channel` for `kumikit update`.
fn parse_channel(raw: &str) -> Result<kumikit_registry::release::ReleaseChannel, String> {
    kumikit_registry::release::ReleaseChannel::parse(raw)
        .ok_or_else(|| format!("unknown channel `{raw}` (expected `stable` or `nightly`)"))
}

fn target(socket: Option<String>, data_dir: Option<PathBuf>) -> Result<cli::Target> {
    let platform = Platform::current();
    let data_dir = match data_dir {
        Some(d) => d,
        None => paths::data_dir(platform, &paths::process_env)
            .context("cannot find a data directory; pass --data-dir")?,
    };
    let address = socket.unwrap_or_else(|| {
        paths::default_address(platform, &paths::process_env, transport::current_uid())
    });
    Ok(cli::Target { data_dir, address })
}

async fn run_plugin(
    socket: Option<String>,
    data_dir: Option<PathBuf>,
    action: PluginAction,
) -> Result<()> {
    let out = &mut cli::Stdout;
    match action {
        PluginAction::Pack {
            dir,
            output,
            key,
            sign,
        } => {
            let key = if key.is_some() || sign {
                Some(kumikit_core::signing::read_key(
                    key.as_deref(),
                    &paths::process_env,
                )?)
            } else {
                None
            };
            cli::pack(&dir, output.as_deref(), key.as_ref(), out)
        }
        PluginAction::Keygen {
            name,
            out: file,
            force,
        } => kumikit_core::signing::keygen(
            &name,
            file.as_deref(),
            force,
            Platform::current(),
            &paths::process_env,
            out,
        ),
        PluginAction::Sign { file, key } => {
            let key = kumikit_core::signing::read_key(key.as_deref(), &paths::process_env)?;
            kumikit_core::signing::sign(&file, &key, out)
        }
        PluginAction::Verify { file, key } => {
            kumikit_core::signing::verify(&file, key.as_deref(), out)
        }
        PluginAction::Add {
            target: what,
            registry,
            replace,
            yes,
        } => {
            let t = target(socket, data_dir)?;
            if registry.is_none() && cli::is_package_path(&what) {
                cli::add(&t, std::path::Path::new(&what), replace, yes, out).await
            } else if replace {
                anyhow::bail!(
                    "--replace is for a .kkp file or a plugin folder; `{what}` is neither (use `kumikit plugin update` for registry plugins)"
                )
            } else {
                cli::add_by_id(&t, &what, registry.as_deref(), yes, out).await
            }
        }
        PluginAction::Check { dir } => cli::check(&dir, out),
        PluginAction::Init {
            kind,
            name,
            id,
            dir,
        } => cli::init(&kind, &name, id.as_deref(), dir.as_deref(), out),
        PluginAction::Docs { topic } => cli::docs(topic.as_deref(), out),
        PluginAction::Skill { out: dir, force } => cli::skill(dir.as_deref(), force, out),
        PluginAction::RegistryEntry {
            file,
            url,
            out: registry,
            github,
            publisher_name,
            early,
        } => cli::registry_entry(
            &file,
            &cli::EntryOptions {
                url,
                registry,
                github,
                publisher_name,
                early,
            },
            out,
        ),
        PluginAction::Logs { id, lines } => {
            cli::logs(&target(socket, data_dir)?, &id, lines, out).await
        }
        PluginAction::Search { words } => {
            cli::search(&target(socket, data_dir)?, &words, out).await
        }
        PluginAction::Update {
            id,
            yes,
            allow_wider,
        } => {
            cli::update(
                &target(socket, data_dir)?,
                id.as_deref(),
                yes,
                allow_wider,
                out,
            )
            .await
        }
        PluginAction::Registry { action } => {
            let t = target(socket, data_dir)?;
            match action {
                RegistryAction::List => cli::registry_list(&t, out).await,
                RegistryAction::Add { url } => cli::registry_add(&t, &url, out).await,
                RegistryAction::Remove { url } => cli::registry_remove(&t, &url, out).await,
            }
        }
        PluginAction::Lock { action } => {
            let t = target(socket, data_dir)?;
            match action {
                LockAction::Export { output } => cli::lock_export(&t, output.as_deref(), out).await,
                LockAction::Import { file, yes } => cli::lock_import(&t, &file, yes, out).await,
            }
        }
        PluginAction::List => cli::list(&target(socket, data_dir)?, out).await,
        PluginAction::Remove { id, yes, keep_data } => {
            cli::remove(&target(socket, data_dir)?, &id, yes, keep_data, out).await
        }
    }
}

/// Finds a bundled `core-plugins/` directory shipped alongside the `kumikit` binary:
/// `<exe dir>/core-plugins` (extracted CLI archive) or `<exe dir>/../share/kumikit/core-plugins`
/// (standard `$HOME/.local/bin` + `$HOME/.local/share/kumikit` install).
fn discover_bundled_plugins() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    let sibling = exe_dir.join("core-plugins");
    if sibling.is_dir() {
        return Some(sibling);
    }
    if exe_dir.file_name().is_some_and(|n| n == "bin")
        && let Some(prefix) = exe_dir.parent()
    {
        let shared = prefix.join("share").join("kumikit").join("core-plugins");
        if shared.is_dir() {
            return Some(shared);
        }
    }
    None
}

async fn run_serve(
    socket: Option<String>,
    data_dir: Option<PathBuf>,
    bundled_plugins: Option<PathBuf>,
    remote: Option<RemoteOptions>,
    exit_when_idle: Option<std::time::Duration>,
    no_self_update: bool,
) -> Result<()> {
    let platform = Platform::current();
    let data_dir = match data_dir {
        Some(d) => d,
        None => paths::data_dir(platform, &paths::process_env)
            .context("cannot find a data directory; pass --data-dir")?,
    };
    let address = socket.unwrap_or_else(|| {
        paths::default_address(platform, &paths::process_env, transport::current_uid())
    });
    let options = ServeOptions {
        data_dir,
        address,
        bundled_plugins,
        remote,
        exit_when_idle,
        no_self_update,
    };
    let ready = std::cell::Cell::new(false);
    let result = serve(
        options,
        |r| {
            ready.set(true);
            announce_ready(r);
        },
        shutdown_signal(),
    )
    .await
    .context("kumikit serve");
    if let Err(e) = &result
        && !ready.get()
    {
        announce_error(e);
    }
    match result? {
        Exit::Stopped => Ok(()),
        Exit::Restart(exe) => kumikit_core::update::spawn_restarted(&exe)
            .with_context(|| format!("restarting into {}", exe.display())),
    }
}

/// Prints `error <message>` instead of `ready` when startup fails, so whoever started the
/// core (the desktop app reads only stdout) can show why (`docs/spec/02-protocol.md`).
#[allow(clippy::print_stdout)]
fn announce_error(e: &anyhow::Error) {
    use std::io::Write;
    println!("error {}", one_line(&format!("{e:#}")));
    let _ = std::io::stdout().flush();
}

/// `text` on one line: line breaks become spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Prints the startup lines scripts wait for (`docs/spec/02-protocol.md`): `remote <url>
/// <fingerprint>` with remote access, then `ready <address>` last.
#[allow(clippy::print_stdout)]
fn announce_ready(ready: &Ready) {
    use std::io::Write;
    if let Some((url, fingerprint)) = &ready.remote {
        println!("remote {url} {fingerprint}");
    }
    println!("ready {}", ready.address);
    let _ = std::io::stdout().flush();
}

/// Registers for SIGTERM and SIGINT (Ctrl+C on Windows) now, before `serve` prints
/// `ready`, and returns a future that completes on the first. Registering lazily, when
/// the future is first polled, left a window after `ready` in which a SIGTERM killed the
/// core without a clean shutdown.
fn shutdown_signal() -> impl std::future::Future<Output = ()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let term = signal(SignalKind::terminate());
        let int = signal(SignalKind::interrupt());
        async move {
            match (term, int) {
                (Ok(mut term), Ok(mut int)) => {
                    tokio::select! {
                        _ = term.recv() => {}
                        _ = int.recv() => {}
                    }
                }
                (term, int) => {
                    for e in [term.err(), int.err()].into_iter().flatten() {
                        tracing::warn!(error = %e, "cannot listen for a shutdown signal");
                    }
                    std::future::pending::<()>().await;
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let ctrl_c = tokio::signal::windows::ctrl_c();
        async move {
            match ctrl_c {
                Ok(mut c) => {
                    c.recv().await;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "cannot listen for Ctrl+C");
                    std::future::pending::<()>().await;
                }
            }
        }
    }
}

/// Logs to stderr. `KUMIKIT_LOG` takes targets like `info` or `kumikit_core=debug`;
/// the default is `warn`. Message bodies are never logged at `info` or above.
fn init_logging() {
    use tracing_subscriber::filter::Targets;
    use tracing_subscriber::prelude::*;
    let filter: Targets = paths::process_env("KUMIKIT_LOG")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(tracing::Level::WARN));
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer().with_writer(kumikit_core::logwriter::RedactingStderr),
        )
        .with(filter)
        .init();
}
