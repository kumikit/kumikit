//! Release manifests in CI (`docs/spec/10-distribution.md#application-updates`,
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! The core and the desktop release on separate trains. Each release writes its own
//! signed `release.json` (that release only, [`write_release`]), then merges it into its
//! channel's manifest, which keeps the other product's latest release ([`merge_into`]).
//! A desktop release first checks the core it bundles to seed a first install
//! ([`check_seed`]).

use std::path::{Path, PathBuf};

use kumikit_package::PublicKey;
use kumikit_package::signature::SigningKey;
use kumikit_protocol::PROTOCOL_VERSION;
use kumikit_registry::release::{
    BuildRelease, RELEASE_MANIFEST_FORMAT, RELEASE_MANIFEST_NAME, Release, ReleaseError,
    ReleaseManifest, build_manifest_from_dir, merge_manifest, sha256_file_hex, sign_manifest,
    verify_release_bytes,
};

/// The core targets a desktop release bundles a seed core for: one per installer platform.
pub const SEED_TARGETS: [&str; 3] = [
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
];

fn io(path: &Path, e: std::io::Error) -> ReleaseError {
    ReleaseError::Invalid(format!("{}: {e}", path.display()))
}

/// Reads a `release.json` and its sibling `.sig`, verified with `key`.
pub fn read_signed(path: &Path, key: PublicKey) -> Result<ReleaseManifest, ReleaseError> {
    let json = std::fs::read(path).map_err(|e| io(path, e))?;
    let sig_path = sig_path(path);
    let sig = std::fs::read_to_string(&sig_path).map_err(|e| io(&sig_path, e))?;
    verify_release_bytes(&json, &sig, key)
}

fn sig_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sig");
    PathBuf::from(name)
}

/// Signs `manifest` and writes `release.json` and `release.json.sig` into `out_dir`.
pub fn write_signed(
    manifest: &ReleaseManifest,
    key: &SigningKey,
    out_dir: &Path,
) -> Result<PathBuf, ReleaseError> {
    std::fs::create_dir_all(out_dir).map_err(|e| io(out_dir, e))?;
    let (json, sig) = sign_manifest(manifest, key)?;
    verify_release_bytes(&json, &sig, key.public())?;
    let path = out_dir.join(RELEASE_MANIFEST_NAME);
    std::fs::write(&path, &json).map_err(|e| io(&path, e))?;
    let sig_file = sig_path(&path);
    std::fs::write(&sig_file, &sig).map_err(|e| io(&sig_file, e))?;
    Ok(path)
}

/// Builds a release's own manifest from staged assets, with this build's protocol
/// version, and writes it signed into `out_dir`.
pub fn write_release(
    mut build: BuildRelease,
    assets_dir: &Path,
    key: &SigningKey,
    out_dir: &Path,
) -> Result<ReleaseManifest, ReleaseError> {
    build.protocol = PROTOCOL_VERSION.to_string();
    let manifest = build_manifest_from_dir(&build, assets_dir)?;
    write_signed(&manifest, key, out_dir)?;
    Ok(manifest)
}

/// Merges the signed release manifest `release` into the channel manifest `base` (when
/// it exists) and writes the result signed into `out_dir`. Both must verify with `key`.
/// A `base` in another format (format 1, from before the trains split) is replaced: the
/// format changed without backward compatibility.
pub fn merge_into(
    base: &Path,
    release: &Path,
    key: &SigningKey,
    out_dir: &Path,
) -> Result<(ReleaseManifest, Option<String>), ReleaseError> {
    let update = read_signed(release, key.public())?;
    let mut note = None;
    let base = if base.is_file() {
        let raw = std::fs::read(base).map_err(|e| io(base, e))?;
        let format = serde_json::from_slice::<serde_json::Value>(&raw)
            .ok()
            .and_then(|v| v["format"].as_u64());
        if format == Some(u64::from(RELEASE_MANIFEST_FORMAT)) {
            Some(read_signed(base, key.public())?)
        } else {
            note = Some(format!(
                "{} has format {}; starting a format {RELEASE_MANIFEST_FORMAT} manifest",
                base.display(),
                format.map_or_else(|| "unknown".to_owned(), |f| f.to_string())
            ));
            None
        }
    } else {
        None
    };
    let merged = merge_manifest(base, update)?;
    write_signed(&merged, key, out_dir)?;
    Ok((merged, note))
}

/// Checks the core a desktop release bundles: its own signed `release.json` verifies with
/// `key`, it speaks this build's protocol, and the archives in `assets_dir` for every
/// [`SEED_TARGETS`] match the hashes it signs. Returns the core release.
pub fn check_seed(
    manifest: &Path,
    assets_dir: &Path,
    key: PublicKey,
) -> Result<Release, ReleaseError> {
    let manifest = read_signed(manifest, key)?;
    let Some(core) = manifest.core else {
        return Err(ReleaseError::Invalid(
            "the seed core's manifest lists no core".into(),
        ));
    };
    if core.protocol != PROTOCOL_VERSION.to_string() {
        return Err(ReleaseError::Invalid(format!(
            "core {} speaks protocol {}, but this desktop speaks {PROTOCOL_VERSION}; pin a core of the same protocol",
            core.version, core.protocol
        )));
    }
    for target in SEED_TARGETS {
        let Some(asset) = core.assets.get(target) else {
            return Err(ReleaseError::Unsupported(format!(
                "core {} has no archive for {target}",
                core.version
            )));
        };
        let name = asset.url.rsplit('/').next().unwrap_or_default();
        let file = assets_dir.join(name);
        let actual = sha256_file_hex(&file).map_err(|e| io(&file, e))?;
        if actual != asset.sha256 {
            return Err(ReleaseError::Untrusted(format!(
                "{name} does not match the hash core {} signs",
                core.version
            )));
        }
    }
    Ok(core)
}

#[cfg(test)]
mod tests {
    use kumikit_registry::release::{Product, ReleaseChannel};

    use super::*;

    fn build(product: Product, version: &str) -> BuildRelease {
        BuildRelease {
            product,
            version: version.into(),
            base_url: "https://example.invalid/dl".into(),
            published_at: "2026-12-19T00:00:00Z".into(),
            notes_url: "https://example.invalid/notes".into(),
            notes: None,
            protocol: String::new(),
            data_schema: (product == Product::Core).then_some(7),
            seed_core: (product == Product::Desktop).then(|| "0.2.0".to_owned()),
        }
    }

    fn core_assets(dir: &Path, version: &str) {
        for target in SEED_TARGETS {
            let ext = if target.contains("windows") {
                "zip"
            } else {
                "tar.gz"
            };
            let name = format!("kumikit-v{version}-{target}.{ext}");
            std::fs::write(dir.join(&name), &name).unwrap();
        }
    }

    #[test]
    fn a_core_and_a_desktop_release_merge_into_one_channel_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        core_assets(&assets, "0.2.0");
        std::fs::write(assets.join("Kumikit-v0.2.0-x86_64.AppImage"), b"app").unwrap();

        let core = write_release(
            build(Product::Core, "0.2.0"),
            &assets,
            &key,
            &dir.path().join("core"),
        )
        .unwrap();
        assert_eq!(core.core.unwrap().protocol, PROTOCOL_VERSION.to_string());
        write_release(
            build(Product::Desktop, "0.2.0"),
            &assets,
            &key,
            &dir.path().join("desktop"),
        )
        .unwrap();

        // The branch still holds a format 1 manifest: it is replaced.
        let channel = dir.path().join("branch");
        std::fs::create_dir_all(&channel).unwrap();
        std::fs::write(channel.join("release.json"), r#"{"format":1}"#).unwrap();
        let (merged, note) = merge_into(
            &channel.join("release.json"),
            &dir.path().join("core/release.json"),
            &key,
            &channel,
        )
        .unwrap();
        assert!(note.unwrap().contains("format 1"));
        assert!(merged.desktop.is_none());
        let (merged, note) = merge_into(
            &channel.join("release.json"),
            &dir.path().join("desktop/release.json"),
            &key,
            &channel,
        )
        .unwrap();
        assert_eq!(note, None);
        assert_eq!(merged.channel, ReleaseChannel::Stable);
        assert_eq!(merged.core.unwrap().version, "0.2.0");
        assert_eq!(merged.desktop.unwrap().tag, "desktop-v0.2.0");
        // The result is signed.
        assert!(read_signed(&channel.join("release.json"), key.public()).is_ok());

        // A manifest signed by another key is not merged.
        let (other, _) = SigningKey::generate().unwrap();
        assert!(
            merge_into(
                &channel.join("release.json"),
                &dir.path().join("core/release.json"),
                &other,
                &channel,
            )
            .is_err()
        );
    }

    #[test]
    fn a_seed_core_must_match_its_signed_hashes_and_the_protocol() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let assets = dir.path().join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        core_assets(&assets, "0.2.0");
        let out = dir.path().join("seed");
        write_release(build(Product::Core, "0.2.0"), &assets, &key, &out).unwrap();
        let manifest = out.join("release.json");

        let seed = check_seed(&manifest, &assets, key.public()).unwrap();
        assert_eq!(seed.version, "0.2.0");

        // A tampered archive is refused.
        std::fs::write(
            assets.join("kumikit-v0.2.0-aarch64-apple-darwin.tar.gz"),
            b"evil",
        )
        .unwrap();
        let err = check_seed(&manifest, &assets, key.public()).unwrap_err();
        assert!(matches!(err, ReleaseError::Untrusted(_)), "{err}");

        // A core of another protocol is refused.
        core_assets(&assets, "0.2.0");
        let mut other = read_signed(&manifest, key.public()).unwrap();
        other.core.as_mut().unwrap().protocol = "0.1".into();
        write_signed(&other, &key, &out).unwrap();
        let err = check_seed(&manifest, &assets, key.public()).unwrap_err();
        assert!(err.to_string().contains("pin a core"), "{err}");
    }
}
