//! Native child webviews for UI plugins (`ctx.ui.webview`, ADR 0042). A plugin's page is a
//! separate webview placed over its slot's rectangle in the main window. It gets no
//! Kumikit IPC (the app's capability names only the main webview), its own data store per
//! plugin, and only `http`, `https` and `about:blank` pages.
//!
//! This module holds the rules; `main.rs` builds the webviews with Tauri.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

/// Longest URL a plugin may open, in bytes.
pub const MAX_URL: usize = 8192;

/// Most child webviews open at once, across plugins.
pub const MAX_WEBVIEWS: usize = 16;

/// Why a webview request was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebviewError {
    /// Not an `http`, `https` or `about:blank` URL, or too long.
    #[error("only http and https pages can be shown: {0}")]
    Url(String),
    /// The plugin id is not one.
    #[error("`{0}` is not a plugin id")]
    Plugin(String),
    /// Bounds that are not finite, or negative sizes.
    #[error("the webview's bounds are not valid")]
    Bounds,
    /// No webview by that label, or not a plugin's.
    #[error("no webview {0}")]
    Unknown(String),
    /// Too many webviews are open.
    #[error("too many web pages are open (at most {MAX_WEBVIEWS})")]
    TooMany,
}

/// A rectangle in the main webview's CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Bounds {
    /// The bounds, if every value is finite and the size is not negative. Positions are
    /// rounded to whole pixels so a fractional layout does not blur the page.
    pub fn checked(self) -> Result<Bounds, WebviewError> {
        let all = [self.x, self.y, self.width, self.height];
        if all.iter().any(|v| !v.is_finite()) || self.width < 0.0 || self.height < 0.0 {
            return Err(WebviewError::Bounds);
        }
        Ok(Bounds {
            x: self.x.round(),
            y: self.y.round(),
            width: self.width.round().min(100_000.0),
            height: self.height.round().min(100_000.0),
        })
    }
}

/// What the page in a child webview is doing; sent to the main webview on the channel
/// given to `webview_create`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WebviewEvent {
    /// A page started loading.
    Loading {
        /// Its URL.
        url: String,
    },
    /// A page finished loading.
    Loaded {
        /// Its URL.
        url: String,
    },
    /// The page's title changed.
    Title {
        /// The new title.
        title: String,
    },
    /// The page asked for a new window (a link with `target=_blank`, `window.open`); it
    /// was not opened, the plugin decides.
    NewWindow {
        /// The URL it wanted to open.
        url: String,
    },
    /// The page tried to go somewhere other than `http`/`https`; it was stopped.
    Blocked {
        /// Where it tried to go.
        url: String,
    },
    /// The user picked an element (`webview_pick`, ADR 0051).
    Picked {
        /// The element.
        element: crate::automate::PickedElement,
    },
    /// The pick ended without an element: the user pressed Escape or the page changed.
    PickEnded,
}

/// Checks a URL a plugin asks for: `http` or `https` with a host, or `about:blank`.
pub fn check_url(raw: &str) -> Result<Url, WebviewError> {
    if raw.len() > MAX_URL {
        return Err(WebviewError::Url("the address is too long".into()));
    }
    let url = Url::parse(raw).map_err(|e| WebviewError::Url(format!("{raw} ({e})")))?;
    if allowed(&url) {
        Ok(url)
    } else {
        Err(WebviewError::Url(raw.to_owned()))
    }
}

/// Whether a page may be shown: `http`/`https` with a host, or `about:blank`. Everything
/// else (the app's own schemes, `file:`, `data:`, `javascript:`) is refused, also when
/// the page itself navigates there.
pub fn allowed(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.host_str().is_some_and(|h| !app_host(h)),
        "about" => url.as_str() == "about:blank",
        _ => false,
    }
}

/// Hosts that are the app itself on Windows, where WebView2 serves custom schemes as
/// `http://<scheme>.localhost`: the UI, plugin files, Tauri's IPC and asset endpoints.
/// Refused everywhere, so a plugin page never loads the app.
fn app_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let Some(name) = host.strip_suffix(".localhost") else {
        return false;
    };
    let app = [
        crate::assets::APP_SCHEME,
        crate::assets::PLUGIN_SCHEME,
        "ipc",
        "tauri",
        "asset",
    ];
    app.contains(&name) || app.iter().any(|a| name.ends_with(&format!(".{a}")))
}

/// Whether a plugin id is one (`publisher.name`, lower case); it names a directory.
pub fn check_plugin(id: &str) -> Result<(), WebviewError> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.contains('.')
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(WebviewError::Plugin(id.to_owned()))
    }
}

/// The data directory of a plugin's webviews (cookies, storage, cache), apart from the
/// app's and other plugins'.
pub fn data_dir(client: &Path, plugin: &str) -> PathBuf {
    client.join("webviews").join(plugin)
}

/// The data store of a plugin's webviews on macOS, which keys stores by a 16-byte id.
pub fn data_store_id(plugin: &str) -> [u8; 16] {
    let digest = Sha256::digest(format!("kumikit-webview:{plugin}").as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id
}

/// The child webviews by label, with the plugin each belongs to.
#[derive(Debug, Default)]
pub struct Webviews {
    next: AtomicU64,
    open: Mutex<HashMap<String, String>>,
}

impl Webviews {
    fn open(&self) -> MutexGuard<'_, HashMap<String, String>> {
        // The map stays consistent even if a holder panicked.
        self.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reserves a label for a new webview of `plugin`.
    pub fn reserve(&self, plugin: &str) -> Result<String, WebviewError> {
        check_plugin(plugin)?;
        let mut open = self.open();
        if open.len() >= MAX_WEBVIEWS {
            return Err(WebviewError::TooMany);
        }
        let label = format!(
            "plugin-web-{}",
            self.next.fetch_add(1, Ordering::Relaxed) + 1
        );
        open.insert(label.clone(), plugin.to_owned());
        Ok(label)
    }

    /// Checks that `label` is an open plugin webview (never the app's own).
    pub fn get(&self, label: &str) -> Result<String, WebviewError> {
        self.open()
            .get(label)
            .cloned()
            .ok_or_else(|| WebviewError::Unknown(label.to_owned()))
    }

    /// Forgets a webview. False if it was not open.
    pub fn remove(&self, label: &str) -> bool {
        self.open().remove(label).is_some()
    }

    /// Forgets every webview; returns their labels.
    pub fn drain(&self) -> Vec<String> {
        self.open().drain().map(|(l, _)| l).collect()
    }

    /// The number of open webviews.
    pub fn len(&self) -> usize {
        self.open().len()
    }

    /// True when none is open.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_shown() {
        for ok in [
            "https://example.com/",
            "http://localhost:5173/",
            "http://127.0.0.1:8080/x?y#z",
            "about:blank",
            "http://myapp.localhost:3000/",
        ] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "kumikit-app://localhost/index.html",
            "kumikit-plugin://x/",
            "tauri://localhost/",
            "http://ipc.localhost/bridge_send",
            "http://kumikit-app.localhost/index.html",
            "https://KUMIKIT-PLUGIN.localhost./x/index.html",
            "http://tauri.localhost/",
            "file:///etc/passwd",
            "data:text/html,hi",
            "javascript:alert(1)",
            "about:config",
            "blob:https://example.com/1",
            "not a url",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(check_url(&format!("https://e.com/{}", "a".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn plugin_ids_are_safe_directory_names() {
        assert!(check_plugin("acme.browser").is_ok());
        assert!(check_plugin("acme.web-view_2").is_ok());
        for bad in [
            "", "acme", "../x.y", "a..b", ".a.b", "Acme.B", "a/b.c", "a\\b.c",
        ] {
            assert!(check_plugin(bad).is_err(), "{bad}");
        }
        let a = data_dir(Path::new("/c"), "acme.browser");
        assert_eq!(a, Path::new("/c/webviews/acme.browser"));
        assert_ne!(data_store_id("acme.a"), data_store_id("acme.b"));
    }

    #[test]
    fn bounds_must_be_finite_and_not_negative() {
        let b = Bounds {
            x: 10.4,
            y: 20.6,
            width: 300.2,
            height: 200.0,
        };
        assert_eq!(
            b.checked().unwrap(),
            Bounds {
                x: 10.0,
                y: 21.0,
                width: 300.0,
                height: 200.0
            }
        );
        for bad in [
            Bounds { width: -1.0, ..b },
            Bounds { x: f64::NAN, ..b },
            Bounds {
                height: f64::INFINITY,
                ..b
            },
        ] {
            assert_eq!(bad.checked(), Err(WebviewError::Bounds));
        }
    }

    #[test]
    fn labels_are_only_for_plugin_webviews() {
        let w = Webviews::default();
        let a = w.reserve("acme.browser").unwrap();
        assert!(a.starts_with("plugin-web-"));
        assert_eq!(w.get(&a).unwrap(), "acme.browser");
        assert!(w.get("main").is_err(), "the app's own webview is never one");
        assert!(w.remove(&a));
        assert!(!w.remove(&a));
        for _ in 0..MAX_WEBVIEWS {
            w.reserve("acme.browser").unwrap();
        }
        assert_eq!(w.reserve("acme.browser"), Err(WebviewError::TooMany));
        assert_eq!(w.drain().len(), MAX_WEBVIEWS);
        assert!(w.is_empty());
    }

    #[test]
    fn pick_events_are_what_the_ui_kernel_reads() {
        let element = crate::automate::PickedElement {
            url: "https://example.com/".into(),
            title: "Example".into(),
            selector: "#go".into(),
            tag: "button".into(),
            text: "Go".into(),
            markup: "<button id=\"go\">Go</button>".into(),
            bounds: crate::automate::Rect {
                x: 1.0,
                y: 2.0,
                width: 30.0,
                height: 20.0,
            },
        };
        let v = serde_json::to_value(WebviewEvent::Picked { element }).unwrap();
        assert_eq!(v["kind"], "picked");
        assert_eq!(v["element"]["selector"], "#go");
        assert_eq!(v["element"]["bounds"]["width"], 30.0);
        assert_eq!(
            serde_json::to_value(WebviewEvent::PickEnded).unwrap(),
            serde_json::json!({ "kind": "pick_ended" })
        );
    }
}
