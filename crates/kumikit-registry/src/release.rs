//! Signed Kumikit release manifests (`docs/spec/10-distribution.md#application-updates`,
//! [ADR 0031](../../../docs/decisions/0031-signed-release-manifest-and-updates.md),
//! [ADR 0053](../../../docs/decisions/0053-core-and-client-release-independently.md)).
//!
//! A channel's manifest lists the latest core release and the latest desktop release,
//! each with its own version: the two release independently. Shared by the desktop shell
//! (Settings → About), the core (`kumikit update`, `core.update.*`, `kumikit remote
//! install`) and CI (`kumikit-registry release-manifest`). Every manifest is verified
//! against a pinned Ed25519 public key before any URL or SHA-256 hash inside it is trusted.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
#[cfg(feature = "archive")]
use std::path::Component;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kumikit_package::signature::{PublicKey, SigningKey, sign_file_bytes, verify_file_bytes};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fetch::{FetchError, Fetched, Fetcher, Limits};

/// Schema version of `release.json`. Format 1 (one version for core and desktop) is gone.
pub const RELEASE_MANIFEST_FORMAT: u32 = 2;

/// Canonical file name signed inside `release.json.sig`.
pub const RELEASE_MANIFEST_NAME: &str = "release.json";

/// Default URL for the latest signed **stable** release manifest. It is also the URL every
/// release before channels existed checks, so it must keep serving stable releases.
/// Overridable via `KUMIKIT_UPDATE_URL`.
pub const DEFAULT_RELEASE_URL: &str =
    "https://raw.githubusercontent.com/kumikit/kumikit/release-manifest/release.json";

/// Default URL for the latest signed **nightly** release manifest. Overridable via
/// `KUMIKIT_UPDATE_URL`.
pub const DEFAULT_NIGHTLY_RELEASE_URL: &str =
    "https://raw.githubusercontent.com/kumikit/kumikit/release-manifest/nightly/release.json";

/// Pre-release prefix that marks a nightly build (`0.2.0-nightly.20261206`).
pub const NIGHTLY_PRERELEASE_PREFIX: &str = "nightly.";

/// Release channel a build belongs to and follows for updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseChannel {
    /// Tested releases (`X.Y.Z`), cut from a release branch.
    #[default]
    Stable,
    /// Daily builds of `main` (`X.Y.Z-nightly.YYYYMMDD`).
    Nightly,
}

impl ReleaseChannel {
    /// The channel a version belongs to: a `nightly.` pre-release is nightly, anything else
    /// (including the older `-mN` milestone pre-releases) is stable.
    pub fn of_version(version: &str) -> Self {
        match semver::Version::parse(normalize_version(version)) {
            Ok(v) if v.pre.as_str().starts_with(NIGHTLY_PRERELEASE_PREFIX) => Self::Nightly,
            _ => Self::Stable,
        }
    }

    /// Parses `stable` or `nightly`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "stable" => Some(Self::Stable),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    /// The channel name (`stable` or `nightly`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }

    /// The official manifest URL for this channel.
    pub fn default_url(self) -> &'static str {
        match self {
            Self::Stable => DEFAULT_RELEASE_URL,
            Self::Nightly => DEFAULT_NIGHTLY_RELEASE_URL,
        }
    }
}

impl std::fmt::Display for ReleaseChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a release entry is for: the core or the desktop app. They release independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Product {
    /// The `kumikit` core and CLI.
    Core,
    /// The desktop app.
    Desktop,
}

impl Product {
    /// `core` or `desktop`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Desktop => "desktop",
        }
    }

    /// Parses `core` or `desktop`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "core" => Some(Self::Core),
            "desktop" => Some(Self::Desktop),
            _ => None,
        }
    }

    /// The release tag of `version`: `vX.Y.Z` for the core, `desktop-vX.Y.Z` for the desktop.
    pub fn tag(self, version: &str) -> String {
        let version = normalize_version(version);
        match self {
            Self::Core => format!("v{version}"),
            Self::Desktop => format!("desktop-v{version}"),
        }
    }

    /// The version in a release tag of this product, if the tag is one.
    pub fn version_of_tag(self, tag: &str) -> Option<&str> {
        let rest = match self {
            Self::Core => tag.strip_prefix('v')?,
            Self::Desktop => tag.strip_prefix("desktop-v")?,
        };
        semver::Version::parse(rest).ok().map(|_| rest)
    }
}

impl std::fmt::Display for Product {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Default URL prefix for per-tag GitHub Release assets (`{prefix}{tag}/release.json`).
pub const DEFAULT_TAG_URL_PREFIX: &str = "https://github.com/kumikit/kumikit/releases/download/";

/// Pinned official Kumikit release signing public key. Overridable via
/// `KUMIKIT_UPDATE_KEY` for tests and custom builds.
pub const OFFICIAL_RELEASE_KEY: &str = "ed25519:00Ji-S866EV-IwRItk9Gk-M5N--4nvBzbbqvT6MRNNg";

/// Size cap for `release.json` and `release.json.sig` (1 MiB).
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Size cap for downloaded installers and archives (256 MiB; AppImage bundles WebKitGTK).
pub const MAX_ASSET_BYTES: u64 = 256 * 1024 * 1024;

/// Default time limits for large asset downloads.
pub fn asset_limits() -> Limits {
    Limits {
        connect: Duration::from_secs(15),
        request: Duration::from_secs(300),
    }
}

/// Errors while checking, verifying, downloading or extracting a release.
#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    /// Network or URL policy failure.
    #[error("{0}")]
    Fetch(#[from] FetchError),
    /// Missing, malformed, or invalid Ed25519 signature or SHA-256 mismatch.
    #[error("untrusted release: {0}")]
    Untrusted(String),
    /// Malformed manifest JSON, version string, or archive layout.
    #[error("invalid release: {0}")]
    Invalid(String),
    /// No release asset exists for the requested target or install kind.
    #[error("unsupported release target: {0}")]
    Unsupported(String),
    /// Filesystem I/O error.
    #[error("release I/O error: {0}")]
    Io(#[from] io::Error),
}

/// One downloadable binary archive or desktop installer listed in `release.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseAsset {
    /// Download URL (`https://`, loopback `http://`, or `file:` in tests).
    pub url: String,
    /// Lowercase hex SHA-256 digest of the file.
    pub sha256: String,
    /// File size in bytes.
    pub size: u64,
    /// Asset format: `tar.gz`, `zip`, `appimage`, `deb`, `rpm`, `app.tar.gz`, `dmg`, `nsis`.
    pub format: String,
}

/// One release of the core or the desktop app, as listed in `release.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Release {
    /// Semver version without leading `v` (for example `0.2.1` or `0.3.0-nightly.20270105`).
    pub version: String,
    /// Git release tag (`v0.2.1` for the core, `desktop-v0.2.0` for the desktop).
    pub tag: String,
    /// RFC 3339 UTC timestamp when the release was published.
    pub published_at: String,
    /// Human-readable release notes URL.
    pub notes_url: String,
    /// Optional short release summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The protocol version (`MAJOR.MINOR`) this release speaks.
    pub protocol: String,
    /// Core only: the schema version of the data this core reads and writes. Signed, so a
    /// nightly can tell before moving back to this release whether it reads the data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_schema: Option<u32>,
    /// Desktop only: the core version the desktop bundles to seed a first install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_core: Option<String>,
    /// Downloads: core archives keyed by Rust target triple, desktop installers keyed by
    /// `<os>-<arch>-<kind>` (for example `linux-x86_64-appimage`, `linux-x86_64-deb`,
    /// `linux-x86_64-rpm`, `macos-aarch64-app`, `macos-aarch64-dmg`, `windows-x86_64-nsis`).
    #[serde(default)]
    pub assets: BTreeMap<String, ReleaseAsset>,
}

/// The signed `release.json`: the latest core and desktop releases of one channel. A
/// release's own `release.json` (attached to its GitHub release) lists only that release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseManifest {
    /// Manifest format version (must be [`RELEASE_MANIFEST_FORMAT`]).
    pub format: u32,
    /// Channel this manifest was published to. Signed, so a nightly manifest cannot be
    /// served as a stable one.
    pub channel: ReleaseChannel,
    /// The latest core release on this channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<Release>,
    /// The latest desktop release on this channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop: Option<Release>,
}

impl ReleaseManifest {
    /// A manifest holding only `release` of `product`, on the channel of its version.
    pub fn single(product: Product, release: Release) -> Self {
        let mut manifest = ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            channel: ReleaseChannel::of_version(&release.version),
            core: None,
            desktop: None,
        };
        *manifest.slot(product) = Some(release);
        manifest
    }

    /// The release of `product`, if this manifest lists one.
    pub fn release(&self, product: Product) -> Option<&Release> {
        match product {
            Product::Core => self.core.as_ref(),
            Product::Desktop => self.desktop.as_ref(),
        }
    }

    fn slot(&mut self, product: Product) -> &mut Option<Release> {
        match product {
            Product::Core => &mut self.core,
            Product::Desktop => &mut self.desktop,
        }
    }
}

/// Result of comparing a running version against the latest signed release of a product.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    /// Currently running version (without leading `v`).
    pub current_version: String,
    /// Latest signed release version (without leading `v`).
    pub latest_version: String,
    /// True when `latest_version > current_version` by semver ordering.
    pub update_available: bool,
    /// The channel the release was published to.
    pub channel: ReleaseChannel,
    /// The verified release.
    pub release: Release,
}

/// The Rust target triple of the current binary.
pub fn current_target() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        "unknown"
    }
}

/// Maps `uname -s` and `uname -m` from a remote Unix host to a Kumikit release target.
pub fn target_for_uname(os: &str, arch: &str) -> Option<&'static str> {
    match (os.trim(), arch.trim()) {
        ("Linux", "x86_64" | "amd64") => Some("x86_64-unknown-linux-gnu"),
        ("Linux", "aarch64" | "arm64") => Some("aarch64-unknown-linux-gnu"),
        ("Darwin", "arm64" | "aarch64") => Some("aarch64-apple-darwin"),
        ("Darwin", "x86_64") => Some("x86_64-apple-darwin"),
        _ => None,
    }
}

/// Normalizes a version string by trimming whitespace and a leading `v`.
pub fn normalize_version(version: &str) -> &str {
    let trimmed = version.trim();
    trimmed.strip_prefix('v').unwrap_or(trimmed)
}

/// Returns `true` when `candidate` is strictly newer than `current` (see
/// [`compare_versions`]).
pub fn is_newer(current: &str, candidate: &str) -> Result<bool, ReleaseError> {
    let cur = semver::Version::parse(normalize_version(current))
        .map_err(|e| ReleaseError::Invalid(format!("bad current version `{current}`: {e}")))?;
    let next = semver::Version::parse(normalize_version(candidate))
        .map_err(|e| ReleaseError::Invalid(format!("bad release version `{candidate}`: {e}")))?;
    Ok(compare_versions(&next, &cur) == std::cmp::Ordering::Greater)
}

/// Why moving back from a nightly to an older stable release is refused
/// (`docs/spec/10-distribution.md#application-updates`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DowngradeRefused {
    /// Only a nightly build moves back, and only to a stable release.
    #[error("only a nightly build can move back to an older stable release")]
    NotNightlyToStable,
    /// The release is not older than the running build: install it as an update.
    #[error("{release} is not older than this build ({current})")]
    NotOlder {
        /// The running version.
        current: String,
        /// The release version.
        release: String,
    },
    /// The release's manifest does not say which data it reads.
    #[error(
        "Kumikit {release} does not say which data it can read, so moving back to it is not \
         safe; wait for the next stable release"
    )]
    UnknownDataSchema {
        /// The release version.
        release: String,
    },
    /// This build has migrated the data past what the release can read.
    #[error(
        "this nightly has upgraded your data (data schema {data}) past what Kumikit {release} \
         can read (data schema {readable}); stay on this nightly until a newer stable release"
    )]
    DataTooNew {
        /// The release version.
        release: String,
        /// The data's schema version.
        data: u32,
        /// The newest schema the release reads.
        readable: u32,
    },
}

/// Checks that a core running `current` may move back to the older stable core `release`
/// (published on `channel`): `current` is a nightly, `release` is an older stable release,
/// and its signed `data_schema` is at least the local data's `data` schema (`None`: there
/// is no data yet) (ADR 0046).
pub fn check_downgrade(
    current: &str,
    channel: ReleaseChannel,
    release: &Release,
    data: Option<u32>,
) -> Result<(), DowngradeRefused> {
    if ReleaseChannel::of_version(current) != ReleaseChannel::Nightly
        || channel != ReleaseChannel::Stable
        || ReleaseChannel::of_version(&release.version) != ReleaseChannel::Stable
    {
        return Err(DowngradeRefused::NotNightlyToStable);
    }
    if !is_newer(&release.version, current).unwrap_or(false) {
        return Err(DowngradeRefused::NotOlder {
            current: normalize_version(current).to_owned(),
            release: release.version.clone(),
        });
    }
    let Some(readable) = release.data_schema else {
        return Err(DowngradeRefused::UnknownDataSchema {
            release: release.version.clone(),
        });
    };
    match data {
        Some(data) if data > readable => Err(DowngradeRefused::DataTooNew {
            release: release.version.clone(),
            data,
            readable,
        }),
        _ => Ok(()),
    }
}

/// Orders release versions like semver, except that numbers inside a pre-release
/// identifier compare as numbers: `0.1.0-m10.1` is newer than `0.1.0-m9.3`. Plain semver
/// compares `m10` and `m9` as text and would put `m9` (and `m8`) after `m10`. Build
/// metadata is ignored.
pub fn compare_versions(a: &semver::Version, b: &semver::Version) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    (a.major, a.minor, a.patch)
        .cmp(&(b.major, b.minor, b.patch))
        .then_with(|| match (a.pre.is_empty(), b.pre.is_empty()) {
            // A release is newer than any of its pre-releases.
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let (mut xs, mut ys) = (a.pre.split('.'), b.pre.split('.'));
                loop {
                    match (xs.next(), ys.next()) {
                        (None, None) => return Ordering::Equal,
                        (None, Some(_)) => return Ordering::Less,
                        (Some(_), None) => return Ordering::Greater,
                        (Some(x), Some(y)) => match natural(x, y) {
                            Ordering::Equal => {}
                            other => return other,
                        },
                    }
                }
            }
        })
}

/// Compares two pre-release identifiers run by run: digit runs as numbers, other runs as
/// text, and a digit run before a text run (as semver puts numeric identifiers first).
fn natural(x: &str, y: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn runs(s: &str) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let mut start = 0;
        let bytes = s.as_bytes();
        for i in 1..=bytes.len() {
            if i == bytes.len() || bytes[i].is_ascii_digit() != bytes[start].is_ascii_digit() {
                out.push((bytes[start].is_ascii_digit(), &s[start..i]));
                start = i;
            }
        }
        out
    }
    let (rx, ry) = (runs(x), runs(y));
    for ((dx, sx), (dy, sy)) in rx.iter().zip(&ry) {
        let o = match (dx, dy) {
            (true, true) => {
                // Without leading zeros (semver forbids them), the longer number is larger.
                let (tx, ty) = (sx.trim_start_matches('0'), sy.trim_start_matches('0'));
                tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty))
            }
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => sx.cmp(sy),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    rx.len().cmp(&ry.len())
}

/// Sibling `.sig` URL for a `release.json` URL (inserted before any `?` or `#`).
pub fn signature_url(manifest_url: &str) -> String {
    let split = manifest_url.find(['?', '#']).unwrap_or(manifest_url.len());
    format!("{}.sig{}", &manifest_url[..split], &manifest_url[split..])
}

/// Configured manifest URL for `channel`: `KUMIKIT_UPDATE_URL` or the channel's official URL.
pub fn default_release_url(
    env: &dyn Fn(&str) -> Option<String>,
    channel: ReleaseChannel,
) -> String {
    env("KUMIKIT_UPDATE_URL")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| channel.default_url().to_owned())
}

/// Configured trusted public key: `KUMIKIT_UPDATE_KEY` or [`OFFICIAL_RELEASE_KEY`].
pub fn default_trusted_key(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<PublicKey, ReleaseError> {
    let raw = env("KUMIKIT_UPDATE_KEY")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| OFFICIAL_RELEASE_KEY.to_owned());
    PublicKey::parse(&raw)
        .ok_or_else(|| ReleaseError::Invalid(format!("invalid release public key `{raw}`")))
}

/// Fetches, verifies, and downloads signed Kumikit releases.
#[derive(Debug, Clone)]
pub struct ReleaseClient {
    manifest_fetcher: Fetcher,
    asset_fetcher: Fetcher,
    manifest_url: String,
    /// True when `manifest_url` follows the channel (no `KUMIKIT_UPDATE_URL` override).
    channel_url: bool,
    channel: ReleaseChannel,
    tag_url_prefix: Option<String>,
    trusted_key: PublicKey,
}

impl ReleaseClient {
    /// Builds a release client for `channel` from environment overrides
    /// (`KUMIKIT_UPDATE_URL`, `KUMIKIT_UPDATE_KEY`) or official defaults. Nothing is fetched
    /// until called.
    pub fn from_env(
        env: &dyn Fn(&str) -> Option<String>,
        channel: ReleaseChannel,
    ) -> Result<Self, ReleaseError> {
        let custom_url = env("KUMIKIT_UPDATE_URL").filter(|s| !s.trim().is_empty());
        let manifest_url = custom_url
            .clone()
            .unwrap_or_else(|| channel.default_url().to_owned());
        let tag_url_prefix = if custom_url.is_some() {
            None
        } else {
            Some(DEFAULT_TAG_URL_PREFIX.to_owned())
        };
        let trusted_key = default_trusted_key(env)?;
        Ok(ReleaseClient {
            manifest_fetcher: Fetcher::new(Limits::default()),
            asset_fetcher: Fetcher::new(asset_limits()),
            channel_url: custom_url.is_none(),
            manifest_url,
            channel,
            tag_url_prefix,
            trusted_key,
        })
    }

    /// Builds a stable-channel release client with an explicit fetcher, manifest URL and
    /// trusted public key (used by tests and custom mirrors).
    pub fn with_config(
        fetcher: Fetcher,
        manifest_url: impl Into<String>,
        trusted_key: PublicKey,
    ) -> Self {
        ReleaseClient {
            manifest_fetcher: fetcher.clone(),
            asset_fetcher: fetcher,
            manifest_url: manifest_url.into(),
            channel_url: false,
            channel: ReleaseChannel::Stable,
            tag_url_prefix: None,
            trusted_key,
        }
    }

    /// Follows `channel`: [`Self::fetch_latest`] then only accepts manifests signed for it,
    /// and the manifest URL moves to the channel's official URL unless it was overridden.
    pub fn with_channel(mut self, channel: ReleaseChannel) -> Self {
        if self.channel_url {
            self.manifest_url = channel.default_url().to_owned();
        }
        self.channel = channel;
        self
    }

    /// The channel this client follows.
    pub fn channel(&self) -> ReleaseChannel {
        self.channel
    }

    /// Overrides the per-tag URL prefix used by [`Self::fetch_core_version`].
    pub fn with_tag_url_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.tag_url_prefix = Some(prefix.into());
        self
    }

    /// The configured manifest URL.
    pub fn manifest_url(&self) -> &str {
        &self.manifest_url
    }

    /// The pinned public key.
    pub fn trusted_key(&self) -> PublicKey {
        self.trusted_key
    }

    /// Fetches and verifies a signed `release.json` at `url` (plus its sibling `.sig`).
    pub async fn fetch_url(&self, url: &str) -> Result<ReleaseManifest, ReleaseError> {
        let manifest_bytes = match self
            .manifest_fetcher
            .get(url, None, MAX_MANIFEST_BYTES)
            .await?
        {
            Fetched::Body { bytes, .. } => bytes,
            Fetched::NotModified => {
                return Err(ReleaseError::Invalid(
                    "unexpected 304 without cached manifest".into(),
                ));
            }
        };
        let sig_url = signature_url(url);
        let sig_bytes = match self
            .manifest_fetcher
            .get(&sig_url, None, MAX_MANIFEST_BYTES)
            .await
        {
            Ok(Fetched::Body { bytes, .. }) => bytes,
            Ok(Fetched::NotModified) => {
                return Err(ReleaseError::Untrusted(
                    "release signature missing (304)".into(),
                ));
            }
            Err(e) => {
                return Err(ReleaseError::Untrusted(format!(
                    "cannot fetch release signature ({sig_url}): {e}"
                )));
            }
        };
        let sig_text = String::from_utf8(sig_bytes)
            .map_err(|_| ReleaseError::Untrusted("release signature is not UTF-8".into()))?;
        verify_release_bytes(&manifest_bytes, &sig_text, self.trusted_key)
    }

    /// Fetches and verifies the latest signed release manifest of the client's channel. A
    /// manifest signed for another channel is refused.
    pub async fn fetch_latest(&self) -> Result<ReleaseManifest, ReleaseError> {
        let manifest = self.fetch_url(&self.manifest_url).await?;
        if manifest.channel != self.channel {
            return Err(ReleaseError::Untrusted(format!(
                "release manifest at {} is for the {} channel, expected {}",
                self.manifest_url, manifest.channel, self.channel
            )));
        }
        Ok(manifest)
    }

    /// Fetches and verifies the signed release of one exact core `version`, whatever its
    /// channel (`kumikit remote install --version`).
    pub async fn fetch_core_version(&self, version: &str) -> Result<Release, ReleaseError> {
        let norm = normalize_version(version);
        let matching = |m: ReleaseManifest| {
            m.core
                .filter(|core| normalize_version(&core.version) == norm)
        };
        if let Some(prefix) = &self.tag_url_prefix {
            let tag = Product::Core.tag(norm);
            let tag_url = format!("{prefix}{tag}/{RELEASE_MANIFEST_NAME}");
            match self.fetch_url(&tag_url).await {
                Ok(m) => {
                    return matching(m).ok_or_else(|| {
                        ReleaseError::Untrusted(format!(
                            "release manifest at {tag_url} does not list core {norm}"
                        ))
                    });
                }
                Err(first_err) => {
                    // Fall back to the configured manifest if its core is that version.
                    if let Ok(m) = self.fetch_url(&self.manifest_url).await
                        && let Some(core) = matching(m)
                    {
                        return Ok(core);
                    }
                    return Err(first_err);
                }
            }
        }
        let manifest = self.fetch_url(&self.manifest_url).await?;
        let offered = manifest.core.as_ref().map(|c| c.version.clone());
        matching(manifest).ok_or_else(|| {
            ReleaseError::Unsupported(format!(
                "the manifest offers core {}, but version {norm} was requested",
                offered.as_deref().unwrap_or("none")
            ))
        })
    }

    /// Checks whether a newer signed release of `product` than `current_version` is
    /// available on the client's channel. Only that product's entry is read.
    pub async fn check_update(
        &self,
        product: Product,
        current_version: &str,
    ) -> Result<UpdateCheck, ReleaseError> {
        let manifest = self.fetch_latest().await?;
        let channel = manifest.channel;
        let Some(release) = manifest.release(product).cloned() else {
            return Err(ReleaseError::Unsupported(format!(
                "the {channel} channel has no {product} release yet"
            )));
        };
        let current = normalize_version(current_version).to_owned();
        let latest = normalize_version(&release.version).to_owned();
        let update_available = is_newer(&current, &latest)?;
        Ok(UpdateCheck {
            current_version: current,
            latest_version: latest,
            update_available,
            channel,
            release,
        })
    }

    /// Downloads `asset` to `dest_path`, verifying its SHA-256 digest against the signed
    /// manifest. If `dest_path` already exists with the expected SHA-256, it is reused
    /// without hitting the network.
    pub async fn download_verified(
        &self,
        asset: &ReleaseAsset,
        dest_path: &Path,
    ) -> Result<PathBuf, ReleaseError> {
        validate_sha256(&asset.sha256)?;
        if dest_path.is_file()
            && let Ok(existing) = sha256_file_hex(dest_path)
            && existing == asset.sha256
        {
            return Ok(dest_path.to_path_buf());
        }
        let bytes = match self
            .asset_fetcher
            .get(&asset.url, None, MAX_ASSET_BYTES)
            .await?
        {
            Fetched::Body { bytes, .. } => bytes,
            Fetched::NotModified => {
                return Err(ReleaseError::Invalid(
                    "unexpected 304 downloading release asset".into(),
                ));
            }
        };
        let actual = sha256_bytes_hex(&bytes);
        if actual != asset.sha256 {
            return Err(ReleaseError::Untrusted(format!(
                "SHA-256 mismatch for {}: expected {}, got {actual}",
                asset.url, asset.sha256
            )));
        }
        if let Some(parent) = dest_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let dest = dest_path.to_path_buf();
        tokio::task::spawn_blocking(move || write_atomic(&dest, &bytes))
            .await
            .map_err(|e| ReleaseError::Io(io::Error::other(e.to_string())))??;
        Ok(dest_path.to_path_buf())
    }
}

/// Verifies `manifest_bytes` against `signature` with `trusted_key` and parses/validates
/// the resulting [`ReleaseManifest`].
pub fn verify_release_bytes(
    manifest_bytes: &[u8],
    signature: &str,
    trusted_key: PublicKey,
) -> Result<ReleaseManifest, ReleaseError> {
    verify_file_bytes(
        RELEASE_MANIFEST_NAME,
        manifest_bytes,
        signature,
        Some(trusted_key),
    )
    .map_err(|e| ReleaseError::Untrusted(e.to_string()))?;
    let manifest: ReleaseManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| ReleaseError::Invalid(format!("cannot parse release.json: {e}")))?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Serializes and signs a [`ReleaseManifest`], returning `(json_bytes, signature_text)`.
pub fn sign_manifest(
    manifest: &ReleaseManifest,
    key: &SigningKey,
) -> Result<(Vec<u8>, String), ReleaseError> {
    validate_manifest(manifest)?;
    let mut json = serde_json::to_vec_pretty(manifest)
        .map_err(|e| ReleaseError::Invalid(format!("cannot serialize release.json: {e}")))?;
    json.push(b'\n');
    let sig = sign_file_bytes(RELEASE_MANIFEST_NAME, &json, key)
        .map_err(|e| ReleaseError::Invalid(e.to_string()))?;
    Ok((json, sig))
}

/// Validates a parsed [`ReleaseManifest`]: the format, at least one release, and each
/// release's fields for its product and channel.
pub fn validate_manifest(manifest: &ReleaseManifest) -> Result<(), ReleaseError> {
    if manifest.format != RELEASE_MANIFEST_FORMAT {
        return Err(ReleaseError::Invalid(format!(
            "unsupported release manifest format {} (expected {RELEASE_MANIFEST_FORMAT})",
            manifest.format
        )));
    }
    if manifest.core.is_none() && manifest.desktop.is_none() {
        return Err(ReleaseError::Invalid(
            "release manifest lists no release".into(),
        ));
    }
    for product in [Product::Core, Product::Desktop] {
        if let Some(release) = manifest.release(product) {
            validate_release(product, manifest.channel, release)?;
        }
    }
    Ok(())
}

fn validate_release(
    product: Product,
    channel: ReleaseChannel,
    release: &Release,
) -> Result<(), ReleaseError> {
    let invalid = |what: String| ReleaseError::Invalid(format!("{product} release: {what}"));
    semver::Version::parse(normalize_version(&release.version))
        .map_err(|e| invalid(format!("invalid version `{}`: {e}", release.version)))?;
    if ReleaseChannel::of_version(&release.version) != channel {
        return Err(invalid(format!(
            "version {} does not belong to the {channel} channel",
            release.version
        )));
    }
    if release.tag.trim().is_empty() {
        return Err(invalid("the tag is empty".into()));
    }
    if kumikit_protocol::ProtocolVersion::parse(&release.protocol).is_none() {
        return Err(invalid(format!(
            "invalid protocol version `{}`",
            release.protocol
        )));
    }
    match product {
        Product::Core if release.seed_core.is_some() => {
            return Err(invalid("a core has no seed core".into()));
        }
        Product::Desktop if release.data_schema.is_some() => {
            return Err(invalid("only a core has a data schema".into()));
        }
        Product::Desktop => {
            let seed = release.seed_core.as_deref().unwrap_or_default();
            semver::Version::parse(normalize_version(seed))
                .map_err(|e| invalid(format!("invalid seed core `{seed}`: {e}")))?;
        }
        Product::Core => {}
    }
    for (k, asset) in &release.assets {
        validate_sha256(&asset.sha256)
            .map_err(|_| invalid(format!("asset `{k}` has invalid sha256 `{}`", asset.sha256)))?;
        if asset.url.trim().is_empty() {
            return Err(invalid(format!("asset `{k}` has empty url")));
        }
    }
    Ok(())
}

/// What [`build_manifest_from_dir`] needs besides the staged assets.
#[derive(Debug, Clone)]
pub struct BuildRelease {
    /// The core or the desktop.
    pub product: Product,
    /// The release version (a leading `v` is dropped).
    pub version: String,
    /// Base download URL of the release's assets.
    pub base_url: String,
    /// RFC 3339 publication time.
    pub published_at: String,
    /// Release notes URL.
    pub notes_url: String,
    /// Optional short summary.
    pub notes: Option<String>,
    /// The protocol version the release speaks.
    pub protocol: String,
    /// Core only: the data schema the core reads.
    pub data_schema: Option<u32>,
    /// Desktop only: the bundled seed core's version.
    pub seed_core: Option<String>,
}

/// Builds a release's own [`ReleaseManifest`] (that release only) by scanning staged
/// assets in `assets_dir`: `kumikit-v<version>-<target>.tar.gz|zip` for the core,
/// `Kumikit-v<version>-<suffix>` installers for the desktop. Other files are ignored.
pub fn build_manifest_from_dir(
    build: &BuildRelease,
    assets_dir: &Path,
) -> Result<ReleaseManifest, ReleaseError> {
    let version = normalize_version(&build.version).to_owned();
    semver::Version::parse(&version).map_err(|e| {
        ReleaseError::Invalid(format!("version `{version}` is not valid semver: {e}"))
    })?;
    let base = build.base_url.trim_end_matches('/');
    let mut assets = BTreeMap::new();

    for entry in std::fs::read_dir(assets_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let found: Option<(String, &str)> = match build.product {
            Product::Core => name
                .strip_prefix(&format!("kumikit-v{version}-"))
                .and_then(|rest| {
                    rest.strip_suffix(".tar.gz")
                        .map(|t| (t.to_owned(), "tar.gz"))
                        .or_else(|| rest.strip_suffix(".zip").map(|t| (t.to_owned(), "zip")))
                }),
            Product::Desktop => {
                name.strip_prefix(&format!("Kumikit-v{version}-"))
                    .and_then(|rest| match rest {
                        "x86_64.AppImage" => Some(("linux-x86_64-appimage".to_owned(), "appimage")),
                        "x86_64.deb" => Some(("linux-x86_64-deb".to_owned(), "deb")),
                        "x86_64.rpm" => Some(("linux-x86_64-rpm".to_owned(), "rpm")),
                        "aarch64.app.tar.gz" => {
                            Some(("macos-aarch64-app".to_owned(), "app.tar.gz"))
                        }
                        "aarch64.dmg" => Some(("macos-aarch64-dmg".to_owned(), "dmg")),
                        "x86_64-setup.exe" => Some(("windows-x86_64-nsis".to_owned(), "nsis")),
                        _ => None,
                    })
            }
        };
        if let Some((key, format)) = found {
            assets.insert(
                key,
                ReleaseAsset {
                    url: format!("{base}/{name}"),
                    sha256: sha256_file_hex(&path)?,
                    size: std::fs::metadata(&path)?.len(),
                    format: format.into(),
                },
            );
        }
    }
    if assets.is_empty() {
        return Err(ReleaseError::Invalid(format!(
            "no {} assets for {version} in {}",
            build.product,
            assets_dir.display()
        )));
    }

    let release = Release {
        tag: build.product.tag(&version),
        version,
        published_at: build.published_at.clone(),
        notes_url: build.notes_url.clone(),
        notes: build.notes.clone(),
        protocol: build.protocol.clone(),
        data_schema: build.data_schema,
        seed_core: build.seed_core.clone(),
        assets,
    };
    let manifest = ReleaseManifest::single(build.product, release);
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Puts the releases of `update` (a release's own manifest) into the channel manifest
/// `base`, keeping `base`'s other product. Refuses another channel, and a release older
/// than the one `base` lists (a re-run of an old release must not move a channel back).
/// `None` starts a new channel manifest.
pub fn merge_manifest(
    base: Option<ReleaseManifest>,
    update: ReleaseManifest,
) -> Result<ReleaseManifest, ReleaseError> {
    let mut merged = match base {
        Some(base) if base.channel != update.channel => {
            return Err(ReleaseError::Invalid(format!(
                "cannot merge a {} release into the {} channel's manifest",
                update.channel, base.channel
            )));
        }
        Some(base) => base,
        None => ReleaseManifest {
            format: RELEASE_MANIFEST_FORMAT,
            channel: update.channel,
            core: None,
            desktop: None,
        },
    };
    for product in [Product::Core, Product::Desktop] {
        let Some(new) = update.release(product) else {
            continue;
        };
        if let Some(old) = merged.release(product)
            && is_newer(&new.version, &old.version)?
        {
            return Err(ReleaseError::Invalid(format!(
                "the {} channel already lists {product} {}, newer than {}",
                merged.channel, old.version, new.version
            )));
        }
        *merged.slot(product) = Some(new.clone());
    }
    validate_manifest(&merged)?;
    Ok(merged)
}

/// Extracted contents of a verified core release archive.
#[cfg(feature = "archive")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedCore {
    /// Path to the extracted `kumikit` (or `kumikit.exe`) binary.
    pub binary: PathBuf,
    /// Paths to any bundled `.kkp` files extracted from `core-plugins/`.
    pub core_plugins: Vec<PathBuf>,
}

/// Extracts the `kumikit` (or `kumikit.exe`) binary from a verified core archive into
/// `dest_dir`, refusing path traversal or symlinks.
#[cfg(feature = "archive")]
pub fn extract_core_binary(
    archive: &Path,
    format: &str,
    dest_dir: &Path,
) -> Result<PathBuf, ReleaseError> {
    extract_core_bundle(archive, format, dest_dir).map(|b| b.binary)
}

/// Extracts the `kumikit` binary and any bundled `core-plugins/*.kkp` packages from a
/// verified core archive into `dest_dir`, refusing path traversal or symlinks.
#[cfg(feature = "archive")]
pub fn extract_core_bundle(
    archive: &Path,
    format: &str,
    dest_dir: &Path,
) -> Result<ExtractedCore, ReleaseError> {
    std::fs::create_dir_all(dest_dir)?;
    let bin_name = if cfg!(windows) {
        "kumikit.exe"
    } else {
        "kumikit"
    };
    match format {
        "tar.gz" => {
            let file = std::fs::File::open(archive)?;
            let gz = flate2::read::GzDecoder::new(file);
            let mut tar = tar::Archive::new(gz);
            let mut binary = None;
            let mut core_plugins = Vec::new();
            for entry in tar.entries()? {
                let mut entry = entry?;
                let path = entry
                    .path()
                    .map_err(|e| ReleaseError::Invalid(format!("bad archive path: {e}")))?
                    .into_owned();
                if path.components().any(|c| {
                    matches!(
                        c,
                        Component::ParentDir | Component::RootDir | Component::Prefix(_)
                    )
                }) {
                    return Err(ReleaseError::Untrusted(format!(
                        "unsafe path in release archive: {}",
                        path.display()
                    )));
                }
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                let normal: Vec<&std::ffi::OsStr> = path
                    .components()
                    .filter_map(|c| match c {
                        Component::Normal(s) => Some(s),
                        _ => None,
                    })
                    .collect();
                if normal.len() == 1 && normal[0] == bin_name {
                    let out = dest_dir.join(bin_name);
                    let mut f = std::fs::File::create(&out)?;
                    io::copy(&mut entry, &mut f)?;
                    f.sync_all()?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
                    }
                    binary = Some(out);
                } else if normal.len() == 2
                    && normal[0] == "core-plugins"
                    && Path::new(normal[1]).extension().is_some_and(|e| e == "kkp")
                {
                    let plugins_dir = dest_dir.join("core-plugins");
                    std::fs::create_dir_all(&plugins_dir)?;
                    let out = plugins_dir.join(normal[1]);
                    let mut f = std::fs::File::create(&out)?;
                    io::copy(&mut entry, &mut f)?;
                    f.sync_all()?;
                    core_plugins.push(out);
                }
            }
            core_plugins.sort();
            let binary = binary.ok_or_else(|| {
                ReleaseError::Invalid(format!("{bin_name} was not found in {}", archive.display()))
            })?;
            Ok(ExtractedCore {
                binary,
                core_plugins,
            })
        }
        "zip" => {
            // Windows 10+ ships bsdtar as `tar.exe`, which extracts `.zip` archives cleanly.
            let mut cmd = std::process::Command::new("tar");
            cmd.arg("-xf").arg(archive).arg("-C").arg(dest_dir);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let status = cmd.status()?;
            if !status.success() {
                return Err(ReleaseError::Invalid(format!(
                    "failed to extract {}",
                    archive.display()
                )));
            }
            let binary = dest_dir.join(bin_name);
            if !binary.is_file() {
                return Err(ReleaseError::Invalid(format!(
                    "{bin_name} was not found in {}",
                    archive.display()
                )));
            }
            let mut core_plugins = Vec::new();
            let plugins_dir = dest_dir.join("core-plugins");
            if let Ok(entries) = std::fs::read_dir(&plugins_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && p.extension().is_some_and(|e| e == "kkp") {
                        core_plugins.push(p);
                    }
                }
            }
            core_plugins.sort();
            Ok(ExtractedCore {
                binary,
                core_plugins,
            })
        }
        other => Err(ReleaseError::Unsupported(format!(
            "unsupported core archive format `{other}`"
        ))),
    }
}

/// Computes the lowercase hex SHA-256 digest of a slice.
pub fn sha256_bytes_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes the lowercase hex SHA-256 digest of a file.
pub fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn validate_sha256(hex: &str) -> Result<(), ReleaseError> {
    if hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(ReleaseError::Invalid(format!(
            "invalid SHA-256 digest `{hex}`"
        )))
    }
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dest).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release(version: &str, asset_url: &str, asset_bytes: &[u8]) -> Release {
        let mut assets = BTreeMap::new();
        assets.insert(
            current_target().to_owned(),
            ReleaseAsset {
                url: asset_url.to_owned(),
                sha256: sha256_bytes_hex(asset_bytes),
                size: asset_bytes.len() as u64,
                format: "tar.gz".into(),
            },
        );
        Release {
            version: version.to_owned(),
            tag: format!("v{version}"),
            published_at: "2026-11-25T00:00:00Z".into(),
            notes_url: format!("https://github.com/kumikit/kumikit/releases/tag/v{version}"),
            notes: Some("Test release".into()),
            protocol: "0.27".into(),
            data_schema: None,
            seed_core: None,
            assets,
        }
    }

    fn sample_manifest(version: &str, asset_url: &str, asset_bytes: &[u8]) -> ReleaseManifest {
        ReleaseManifest::single(
            Product::Core,
            sample_release(version, asset_url, asset_bytes),
        )
    }

    fn desktop_release(version: &str, seed: &str) -> Release {
        Release {
            tag: Product::Desktop.tag(version),
            seed_core: Some(seed.into()),
            assets: BTreeMap::new(),
            ..sample_release(version, "file:///x", b"x")
        }
    }

    #[test]
    fn semver_ordering_handles_milestone_prereleases() {
        assert!(is_newer("0.1.0-m7", "0.1.0-m7.4").unwrap());
        assert!(is_newer("0.1.0-m7.4", "0.1.0-m8").unwrap());
        assert!(is_newer("0.1.0-m8", "0.1.0").unwrap());
        assert!(is_newer("v0.1.0", "v0.2.0").unwrap());
        assert!(!is_newer("0.1.0-m8", "0.1.0-m8").unwrap());
        assert!(!is_newer("0.1.0-m8", "0.1.0-m7.4").unwrap());
        // Milestone numbers compare as numbers, not text: m10 comes after m9 and m8.
        assert!(is_newer("0.1.0-m9.3", "0.1.0-m10.1").unwrap());
        assert!(is_newer("0.1.0-m8.1", "0.1.0-m10.1").unwrap());
        assert!(!is_newer("0.1.0-m10.1", "0.1.0-m8.1").unwrap());
        assert!(is_newer("0.1.0-m10", "0.1.0-m10.1").unwrap());
        assert!(is_newer("0.1.0-m10.1", "0.1.0-m10.2").unwrap());
        assert!(is_newer("0.1.0-m99", "0.1.0-m100").unwrap());
        assert!(is_newer("0.1.0-m10.1", "0.1.0").unwrap());
    }

    #[test]
    fn channel_comes_from_the_version() {
        assert_eq!(
            ReleaseChannel::of_version("0.2.0-nightly.20261206"),
            ReleaseChannel::Nightly
        );
        assert_eq!(
            ReleaseChannel::of_version("v0.2.0-nightly.20261206"),
            ReleaseChannel::Nightly
        );
        assert_eq!(ReleaseChannel::of_version("0.2.0"), ReleaseChannel::Stable);
        assert_eq!(
            ReleaseChannel::of_version("0.1.0-m10.4"),
            ReleaseChannel::Stable
        );
        assert_eq!(
            ReleaseChannel::of_version("garbage"),
            ReleaseChannel::Stable
        );
        assert_eq!(
            ReleaseChannel::parse("nightly"),
            Some(ReleaseChannel::Nightly)
        );
        assert_eq!(ReleaseChannel::parse("beta"), None);
    }

    #[test]
    fn nightlies_order_by_date_and_before_their_stable_release() {
        assert!(is_newer("0.2.0-nightly.20261206", "0.2.0-nightly.20261207").unwrap());
        assert!(is_newer("0.2.0-nightly.20261231", "0.2.0-nightly.20270101").unwrap());
        // The stable release a nightly series leads to is newer than every nightly of it.
        assert!(is_newer("0.2.0-nightly.20261231", "0.2.0").unwrap());
        // The next series' nightlies are newer than the last stable release, and stable
        // never offers a downgrade to a nightly user.
        assert!(is_newer("0.2.0", "0.3.0-nightly.20270101").unwrap());
        assert!(!is_newer("0.3.0-nightly.20270101", "0.2.1").unwrap());
        // Older stable clients (milestone pre-releases) move to nightlies of the next version.
        assert!(is_newer("0.1.0", "0.2.0-nightly.20261206").unwrap());
    }

    #[test]
    fn a_nightly_moves_back_only_to_a_stable_release_that_reads_its_data() {
        let stable = |version: &str, schema: Option<u32>| Release {
            data_schema: schema,
            ..sample_release(version, "file:///x", b"x")
        };
        let s = ReleaseChannel::Stable;
        let nightly = "0.3.0-nightly.20270105";
        assert_eq!(
            check_downgrade(nightly, s, &stable("0.2.1", Some(21)), Some(21)),
            Ok(())
        );
        assert_eq!(
            check_downgrade(nightly, s, &stable("0.2.1", Some(22)), Some(21)),
            Ok(())
        );
        // No data yet: nothing to protect.
        assert_eq!(
            check_downgrade(nightly, s, &stable("0.2.1", Some(19)), None),
            Ok(())
        );
        assert_eq!(
            check_downgrade(nightly, s, &stable("0.2.1", Some(19)), Some(21)),
            Err(DowngradeRefused::DataTooNew {
                release: "0.2.1".into(),
                data: 21,
                readable: 19
            })
        );
        assert_eq!(
            check_downgrade(nightly, s, &stable("0.1.0", None), Some(19)),
            Err(DowngradeRefused::UnknownDataSchema {
                release: "0.1.0".into()
            })
        );
        // Not a downgrade: the stable release is newer than the nightly series.
        assert!(matches!(
            check_downgrade(nightly, s, &stable("0.3.0", Some(21)), Some(21)),
            Err(DowngradeRefused::NotOlder { .. })
        ));
        // Only nightly → stable.
        assert_eq!(
            check_downgrade("0.2.1", s, &stable("0.2.0", Some(21)), Some(21)),
            Err(DowngradeRefused::NotNightlyToStable)
        );
        let other_nightly = Release {
            data_schema: Some(21),
            ..sample_release("0.3.0-nightly.20270101", "file:///x", b"x")
        };
        assert_eq!(
            check_downgrade(nightly, ReleaseChannel::Nightly, &other_nightly, Some(21)),
            Err(DowngradeRefused::NotNightlyToStable)
        );
    }

    fn build(product: Product, version: &str) -> BuildRelease {
        BuildRelease {
            product,
            version: version.into(),
            base_url: "https://example.invalid/dl".into(),
            published_at: "2026-12-06T00:00:00Z".into(),
            notes_url: "https://example.invalid/notes".into(),
            notes: None,
            protocol: "0.28".into(),
            data_schema: (product == Product::Core).then_some(19),
            seed_core: (product == Product::Desktop).then(|| "0.2.0".to_owned()),
        }
    }

    #[test]
    fn built_manifests_carry_their_channel_and_product() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "kumikit-v0.2.0-nightly.20261206-x86_64-unknown-linux-gnu.tar.gz",
            "kumikit-v0.2.0-x86_64-pc-windows-msvc.zip",
            "Kumikit-v0.2.0-x86_64.AppImage",
            "Kumikit-v0.2.0-aarch64.app.tar.gz",
            "Kumikit-v0.2.0-x86_64-setup.exe",
            "Kumikit-v0.1.0-x86_64.deb",
        ] {
            std::fs::write(dir.path().join(name), name).unwrap();
        }
        let nightly =
            build_manifest_from_dir(&build(Product::Core, "v0.2.0-nightly.20261206"), dir.path())
                .unwrap();
        assert_eq!(nightly.channel, ReleaseChannel::Nightly);
        let core = nightly.core.unwrap();
        assert_eq!(core.tag, "v0.2.0-nightly.20261206");
        assert_eq!(
            core.assets.keys().collect::<Vec<_>>(),
            ["x86_64-unknown-linux-gnu"]
        );
        assert!(nightly.desktop.is_none());

        let stable = build_manifest_from_dir(&build(Product::Core, "0.2.0"), dir.path()).unwrap();
        assert_eq!(stable.channel, ReleaseChannel::Stable);
        let json = String::from_utf8(serde_json::to_vec(&stable).unwrap()).unwrap();
        assert!(json.contains(r#""format":2"#), "{json}");
        assert!(json.contains(r#""dataSchema":19"#), "{json}");
        assert!(json.contains(r#""protocol":"0.28""#), "{json}");
        assert!(!json.contains("desktop"), "{json}");
        assert_eq!(
            stable.core.unwrap().assets["x86_64-pc-windows-msvc"].format,
            "zip"
        );

        // A desktop release lists only installers, under its own tag, with its seed core.
        let desktop =
            build_manifest_from_dir(&build(Product::Desktop, "0.2.0"), dir.path()).unwrap();
        assert!(desktop.core.is_none());
        let d = desktop.desktop.unwrap();
        assert_eq!(d.tag, "desktop-v0.2.0");
        assert_eq!(d.seed_core.as_deref(), Some("0.2.0"));
        assert_eq!(d.data_schema, None);
        assert_eq!(
            d.assets.keys().collect::<Vec<_>>(),
            [
                "linux-x86_64-appimage",
                "macos-aarch64-app",
                "windows-x86_64-nsis"
            ]
        );

        // No assets for the version: refused.
        assert!(build_manifest_from_dir(&build(Product::Core, "0.9.0"), dir.path()).is_err());
    }

    #[test]
    fn tags_name_the_product() {
        assert_eq!(Product::Core.tag("0.2.1"), "v0.2.1");
        assert_eq!(Product::Desktop.tag("v0.2.0"), "desktop-v0.2.0");
        assert_eq!(
            Product::Desktop.version_of_tag("desktop-v0.3.0-nightly.20270101"),
            Some("0.3.0-nightly.20270101")
        );
        assert_eq!(Product::Core.version_of_tag("desktop-v0.2.0"), None);
        assert_eq!(Product::Desktop.version_of_tag("v0.2.0"), None);
        assert_eq!(Product::parse("desktop"), Some(Product::Desktop));
        assert_eq!(Product::parse("app"), None);
    }

    #[test]
    fn manifests_are_validated_per_product_and_channel() {
        let ok = sample_manifest("0.2.0", "file:///x", b"x");
        assert!(validate_manifest(&ok).is_ok());
        let bad = |m: ReleaseManifest| validate_manifest(&m).unwrap_err().to_string();

        // Format 1 manifests (one version for everything) are not read any more.
        let old = r#"{"format":1,"version":"0.1.0","tag":"v0.1.0","publishedAt":"x","notesUrl":"x","core":{},"desktop":{}}"#;
        assert!(serde_json::from_str::<ReleaseManifest>(old).is_err());
        let mut v1 = ok.clone();
        v1.format = 1;
        assert!(bad(v1).contains("format 1"));

        let empty = ReleaseManifest {
            core: None,
            ..ok.clone()
        };
        assert!(bad(empty).contains("no release"));
        let wrong_channel = ReleaseManifest {
            channel: ReleaseChannel::Nightly,
            ..ok.clone()
        };
        assert!(bad(wrong_channel).contains("nightly channel"));
        let mut no_protocol = ok.clone();
        no_protocol.core.as_mut().unwrap().protocol = "27".into();
        assert!(bad(no_protocol).contains("protocol"));
        let mut seeded_core = ok.clone();
        seeded_core.core.as_mut().unwrap().seed_core = Some("0.1.0".into());
        assert!(bad(seeded_core).contains("no seed core"));
        let mut unseeded =
            ReleaseManifest::single(Product::Desktop, desktop_release("0.2.0", "0.2.0"));
        unseeded.desktop.as_mut().unwrap().seed_core = None;
        assert!(bad(unseeded).contains("seed core"));
        let mut desktop_schema =
            ReleaseManifest::single(Product::Desktop, desktop_release("0.2.0", "0.2.0"));
        desktop_schema.desktop.as_mut().unwrap().data_schema = Some(3);
        assert!(bad(desktop_schema).contains("data schema"));
    }

    #[test]
    fn a_release_merges_into_its_channel_and_keeps_the_other_product() {
        let core = |v: &str| sample_manifest(v, "file:///x", b"x");
        let desktop =
            |v: &str| ReleaseManifest::single(Product::Desktop, desktop_release(v, "0.2.0"));

        let first = merge_manifest(None, core("0.2.0")).unwrap();
        let both = merge_manifest(Some(first), desktop("0.2.0")).unwrap();
        // A core patch release keeps the desktop entry.
        let patched = merge_manifest(Some(both), core("0.2.1")).unwrap();
        assert_eq!(patched.core.as_ref().unwrap().version, "0.2.1");
        assert_eq!(patched.desktop.as_ref().unwrap().version, "0.2.0");
        // Re-running the same release is fine; an older one is refused.
        assert!(merge_manifest(Some(patched.clone()), core("0.2.1")).is_ok());
        let err = merge_manifest(Some(patched.clone()), core("0.2.0")).unwrap_err();
        assert!(err.to_string().contains("newer than 0.2.0"), "{err}");
        // Another channel is refused.
        let err = merge_manifest(Some(patched), core("0.3.0-nightly.20270101")).unwrap_err();
        assert!(
            err.to_string().contains("nightly release into the stable"),
            "{err}"
        );
    }

    #[test]
    fn channel_selects_the_official_manifest_url() {
        let none = |_: &str| None;
        let stable = ReleaseClient::from_env(&none, ReleaseChannel::Stable).unwrap();
        assert_eq!(stable.manifest_url(), DEFAULT_RELEASE_URL);
        let nightly = stable.with_channel(ReleaseChannel::Nightly);
        assert_eq!(nightly.manifest_url(), DEFAULT_NIGHTLY_RELEASE_URL);
        assert_eq!(nightly.channel(), ReleaseChannel::Nightly);
        // An explicit mirror URL is kept whatever the channel.
        let mirror = |k: &str| {
            (k == "KUMIKIT_UPDATE_URL").then(|| "https://mirror.invalid/r.json".to_owned())
        };
        let client = ReleaseClient::from_env(&mirror, ReleaseChannel::Stable)
            .unwrap()
            .with_channel(ReleaseChannel::Nightly);
        assert_eq!(client.manifest_url(), "https://mirror.invalid/r.json");
    }

    #[tokio::test]
    async fn a_manifest_for_another_channel_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let manifest = sample_manifest("0.3.0-nightly.20270101", "file:///x", b"x");
        assert_eq!(manifest.channel, ReleaseChannel::Nightly);
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();
        let url = file_url(&manifest_path);

        // A stable client served a (validly signed) nightly manifest refuses it.
        let stable = ReleaseClient::with_config(Fetcher::default(), url.clone(), key.public());
        assert!(matches!(
            stable.check_update(Product::Core, "0.2.0").await,
            Err(ReleaseError::Untrusted(_))
        ));
        // The same manifest is fine for a nightly client.
        let nightly = stable.with_channel(ReleaseChannel::Nightly);
        let check = nightly.check_update(Product::Core, "0.2.0").await.unwrap();
        assert!(check.update_available);
        assert_eq!(check.channel, ReleaseChannel::Nightly);
        // It lists no desktop: the desktop finds nothing to update to.
        assert!(matches!(
            nightly.check_update(Product::Desktop, "0.2.0").await,
            Err(ReleaseError::Unsupported(_))
        ));
        // `kumikit remote install --version` asks for an exact core from any channel.
        let exact = ReleaseClient::with_config(Fetcher::default(), url, key.public());
        assert_eq!(
            exact
                .fetch_core_version("0.3.0-nightly.20270101")
                .await
                .unwrap()
                .version,
            "0.3.0-nightly.20270101"
        );
        assert!(exact.fetch_core_version("0.2.0").await.is_err());
    }

    /// Each product's check reads only its own entry, with its own version.
    #[tokio::test]
    async fn core_and_desktop_versions_are_checked_independently() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();
        let mut manifest = sample_manifest("0.2.3", "file:///x", b"x");
        manifest.desktop = Some(desktop_release("0.2.0", "0.2.1"));
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let path = dir.path().join("release.json");
        std::fs::write(&path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();
        let client = ReleaseClient::with_config(Fetcher::default(), file_url(&path), key.public());

        let core = client.check_update(Product::Core, "0.2.0").await.unwrap();
        assert!(core.update_available);
        assert_eq!(core.latest_version, "0.2.3");
        let desktop = client
            .check_update(Product::Desktop, "0.2.0")
            .await
            .unwrap();
        assert!(!desktop.update_available);
        assert_eq!(desktop.latest_version, "0.2.0");
        assert_eq!(desktop.release.seed_core.as_deref(), Some("0.2.1"));
    }

    #[test]
    fn target_mapping_from_uname() {
        assert_eq!(
            target_for_uname("Linux", "x86_64"),
            Some("x86_64-unknown-linux-gnu")
        );
        assert_eq!(
            target_for_uname("Linux", "aarch64"),
            Some("aarch64-unknown-linux-gnu")
        );
        assert_eq!(
            target_for_uname("Darwin", "arm64"),
            Some("aarch64-apple-darwin")
        );
        assert_eq!(target_for_uname("FreeBSD", "x86_64"), None);
    }

    #[test]
    fn signature_verification_rejects_tampering_and_wrong_key() {
        let (key, _) = SigningKey::generate().unwrap();
        let (other_key, _) = SigningKey::generate().unwrap();
        let manifest = sample_manifest("0.1.0-m8", "file:///tmp/x.tar.gz", b"payload");
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();

        let parsed = verify_release_bytes(&json, &sig, key.public()).unwrap();
        assert_eq!(parsed, manifest);

        // Wrong key is rejected.
        assert!(matches!(
            verify_release_bytes(&json, &sig, other_key.public()),
            Err(ReleaseError::Untrusted(_))
        ));

        // Tampered JSON is rejected.
        let mut tampered = json.clone();
        tampered[0] = b' ';
        assert!(matches!(
            verify_release_bytes(&tampered, &sig, key.public()),
            Err(ReleaseError::Untrusted(_))
        ));
    }

    fn file_url(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    #[tokio::test]
    async fn client_fetches_verifies_and_downloads_from_file_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let (key, _) = SigningKey::generate().unwrap();

        let archive_path = dir.path().join("kumikit-v0.1.0-m8.tar.gz");
        #[cfg(feature = "archive")]
        {
            let f = std::fs::File::create(&archive_path).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut tar = tar::Builder::new(enc);
            let body = b"#!/bin/sh\necho kumikit 0.1.0-m8\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            let name = if cfg!(windows) {
                "kumikit.exe"
            } else {
                "kumikit"
            };
            tar.append_data(&mut header, name, &body[..]).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }
        #[cfg(not(feature = "archive"))]
        std::fs::write(&archive_path, b"fake-archive-bytes").unwrap();

        let archive_bytes = std::fs::read(&archive_path).unwrap();
        let archive_url = file_url(&archive_path);
        let manifest = sample_manifest("0.1.0-m8", &archive_url, &archive_bytes);
        let (json, sig) = sign_manifest(&manifest, &key).unwrap();
        let manifest_path = dir.path().join("release.json");
        std::fs::write(&manifest_path, &json).unwrap();
        std::fs::write(dir.path().join("release.json.sig"), &sig).unwrap();

        let manifest_url = file_url(&manifest_path);
        let client = ReleaseClient::with_config(Fetcher::default(), manifest_url, key.public());
        let check = client
            .check_update(Product::Core, "0.1.0-m7.4")
            .await
            .unwrap();
        assert!(check.update_available);
        assert_eq!(check.latest_version, "0.1.0-m8");

        let asset = check.release.assets.get(current_target()).unwrap();
        let dest = dir.path().join("cache/archive.tar.gz");
        client.download_verified(asset, &dest).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), archive_bytes);
        #[cfg(feature = "archive")]
        {
            let extracted =
                extract_core_binary(&dest, &asset.format, &dir.path().join("extract")).unwrap();
            assert!(extracted.is_file());
        }

        // Bad hash fails verification.
        let mut bad_asset = asset.clone();
        bad_asset.sha256 = "0".repeat(64);
        assert!(matches!(
            client
                .download_verified(&bad_asset, &dir.path().join("cache/bad.tar.gz"))
                .await,
            Err(ReleaseError::Untrusted(_))
        ));
    }
}
