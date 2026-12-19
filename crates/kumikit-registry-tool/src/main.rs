//! `kumikit-registry`: the plugin registry's checker and index builder.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use kumikit_package::signature::SigningKey;
use kumikit_registry::fetch::{Fetcher, Limits};
use kumikit_registry::release::{BuildRelease, Product};
use kumikit_registry_tool::{CheckOptions, build_index, check, release};

#[derive(Debug, Parser)]
#[command(
    name = "kumikit-registry",
    version,
    about = "Check a Kumikit plugin registry and build its index"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check a registry checkout (a pull request's), against the default branch's.
    Check {
        /// The registry checkout to check.
        dir: PathBuf,
        /// The default branch's checkout, for key continuity and immutable versions.
        #[arg(long)]
        base: Option<PathBuf>,
        /// The pull request's author (GitHub login).
        #[arg(long)]
        author: Option<String>,
        /// Accept only publishers marked `early` (the official registry before 1.0).
        #[arg(long)]
        require_early: bool,
    },
    /// Build index.json from a registry checkout.
    BuildIndex {
        /// The registry checkout.
        dir: PathBuf,
        /// The registry's name, shown to users.
        #[arg(long)]
        name: String,
        /// Where to write the index.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Build and sign a release's own release.json from its staged assets (ADR 0053).
    ReleaseManifest {
        /// `core` or `desktop`.
        #[arg(long)]
        product: String,
        /// The release version (`0.2.1`, `0.3.0-nightly.20270105`; a leading `v` is dropped).
        #[arg(long)]
        version: String,
        /// Directory containing staged release archives and installers.
        #[arg(long)]
        assets_dir: PathBuf,
        /// Base download URL for the assets.
        #[arg(long)]
        base_url: String,
        /// Release notes URL.
        #[arg(long)]
        notes_url: String,
        /// Optional short release summary.
        #[arg(long)]
        notes: Option<String>,
        /// Desktop only: the version of the core it bundles to seed a first install.
        #[arg(long)]
        seed_core: Option<String>,
        /// Directory where `release.json` and `release.json.sig` are written.
        #[arg(long)]
        out_dir: PathBuf,
        /// Path to a PKCS#8 Ed25519 private key PEM file (falls back to `KUMIKIT_SIGNING_KEY`).
        #[arg(long)]
        key: Option<PathBuf>,
    },
    /// Merge a release's signed release.json into a channel's (which may not exist yet),
    /// keeping the other product's release, and sign the result.
    ReleaseMerge {
        /// The channel's current release.json (its .sig next to it).
        #[arg(long)]
        base: PathBuf,
        /// The release's own release.json (its .sig next to it).
        #[arg(long)]
        release: PathBuf,
        /// Directory where the merged `release.json` and `release.json.sig` are written.
        #[arg(long)]
        out_dir: PathBuf,
        /// Path to a PKCS#8 Ed25519 private key PEM file (falls back to `KUMIKIT_SIGNING_KEY`).
        #[arg(long)]
        key: Option<PathBuf>,
    },
    /// Check the core a desktop release bundles: its signed release.json, its protocol,
    /// and the hashes of its downloaded archives. Prints its version.
    ReleaseSeed {
        /// The core release's own release.json (its .sig next to it).
        #[arg(long)]
        manifest: PathBuf,
        /// Directory holding the downloaded core archives.
        #[arg(long)]
        assets_dir: PathBuf,
        /// Path to a PKCS#8 Ed25519 private key PEM file whose public key verifies (falls
        /// back to `KUMIKIT_SIGNING_KEY`, then `KUMIKIT_UPDATE_KEY`, then the official key).
        #[arg(long)]
        key: Option<PathBuf>,
    },
}

#[allow(clippy::print_stdout, clippy::print_stderr)]
fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    let runtime = tokio::runtime::Runtime::new()?;
    match cli.command {
        Command::Check {
            dir,
            base,
            author,
            require_early,
        } => {
            let options = CheckOptions {
                author,
                require_early,
            };
            let errors = runtime.block_on(check(
                &dir,
                base.as_deref(),
                &options,
                &Fetcher::new(Limits::default()),
            ));
            if errors.is_empty() {
                println!("registry ok");
                return Ok(ExitCode::SUCCESS);
            }
            for e in &errors {
                eprintln!("error: {e}");
            }
            Ok(ExitCode::FAILURE)
        }
        Command::BuildIndex { dir, name, output } => {
            let generated = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .context("cannot format the time")?;
            match build_index(&dir, &name, &generated) {
                Ok(index) => {
                    let json = serde_json::to_string_pretty(&index)?;
                    std::fs::write(&output, json)
                        .with_context(|| format!("cannot write {}", output.display()))?;
                    println!(
                        "wrote {} ({} plugins)",
                        output.display(),
                        index.plugins.len()
                    );
                    Ok(ExitCode::SUCCESS)
                }
                Err(errors) => {
                    for e in &errors {
                        eprintln!("error: {e}");
                    }
                    Ok(ExitCode::FAILURE)
                }
            }
        }
        Command::ReleaseManifest {
            product,
            version,
            assets_dir,
            base_url,
            notes_url,
            notes,
            seed_core,
            out_dir,
            key,
        } => {
            let product = Product::parse(&product)
                .with_context(|| format!("unknown product `{product}` (core or desktop)"))?;
            let signing_key = signing_key(key.as_deref())?
                .context("a signing key is needed: --key or KUMIKIT_SIGNING_KEY")?;
            let published_at = time::OffsetDateTime::now_utc()
                .format(&time::format_description::well_known::Rfc3339)
                .context("cannot format the time")?;
            let build = BuildRelease {
                product,
                version,
                base_url,
                published_at,
                notes_url,
                notes,
                protocol: String::new(),
                // Built from the release's commit: the schema its core reads.
                data_schema: (product == Product::Core)
                    .then_some(kumikit_kernel::store::DATA_SCHEMA),
                seed_core,
            };
            let manifest = release::write_release(build, &assets_dir, &signing_key, &out_dir)?;
            let entry = manifest.release(product).context("no release written")?;
            println!(
                "wrote {} {} ({} assets, protocol {}, channel {}) to {}, signed by {}",
                product,
                entry.version,
                entry.assets.len(),
                entry.protocol,
                manifest.channel,
                out_dir.display(),
                signing_key.public()
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::ReleaseMerge {
            base,
            release: own,
            out_dir,
            key,
        } => {
            let signing_key = signing_key(key.as_deref())?
                .context("a signing key is needed: --key or KUMIKIT_SIGNING_KEY")?;
            let (merged, note) = release::merge_into(&base, &own, &signing_key, &out_dir)?;
            if let Some(note) = note {
                eprintln!("note: {note}");
            }
            let version = |p| {
                merged
                    .release(p)
                    .map_or_else(|| "none".to_owned(), |r| r.version.clone())
            };
            println!(
                "{} channel: core {}, desktop {}",
                merged.channel,
                version(Product::Core),
                version(Product::Desktop)
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::ReleaseSeed {
            manifest,
            assets_dir,
            key,
        } => {
            let public = match signing_key(key.as_deref())? {
                Some(k) => k.public(),
                None => kumikit_registry::release::default_trusted_key(&|k| std::env::var(k).ok())?,
            };
            let core = release::check_seed(&manifest, &assets_dir, public)?;
            println!("{}", core.version);
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// The signing key from `--key` or `KUMIKIT_SIGNING_KEY`, if either is given.
fn signing_key(path: Option<&std::path::Path>) -> Result<Option<SigningKey>> {
    let pem = match path {
        Some(path) => Some(
            std::fs::read_to_string(path)
                .with_context(|| format!("cannot read key {}", path.display()))?,
        ),
        None => std::env::var("KUMIKIT_SIGNING_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty()),
    };
    pem.map(|pem| SigningKey::from_pem(&pem).context("invalid Ed25519 signing key"))
        .transpose()
}
