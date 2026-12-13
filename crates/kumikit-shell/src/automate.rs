//! Page automation in plugins' child webviews (ADR 0051): a fixed set of operations
//! (inspect, click, type, pick, snapshot) for UI plugins granted `automate`. The script is
//! compiled in; plugins pass only data (a selector, text), which is embedded as JSON and
//! never run. What the page answers is untrusted: it is parsed into fixed shapes and cut
//! to the documented limits here before it reaches the UI kernel.
//!
//! `automate/native.rs` (included only in `main.rs` so headless binaries using this
//! library do not link WebKitGTK) runs the script and takes snapshots on each platform.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The page script: a function `(op, args) => string`.
const PAGE: &str = include_str!("automate/page.js");

/// Longest answer read from a page, in bytes, before parsing.
pub const MAX_ANSWER: usize = 1 << 20;
/// Longest visible text `inspect` returns, in bytes.
pub const MAX_TEXT: usize = 32 * 1024;
/// Most elements `inspect` returns.
pub const MAX_ELEMENTS: usize = 200;
/// Longest selector a plugin may pass or an element may carry, in bytes.
pub const MAX_SELECTOR: usize = 1024;
/// Longest text a plugin may type, in bytes.
pub const MAX_TYPED: usize = 64 * 1024;
/// Longest accessible name, role or tag kept, in bytes.
const MAX_NAME: usize = 256;
/// Longest text of a picked element, in bytes.
pub const MAX_PICK_TEXT: usize = 2048;
/// Longest markup summary of a picked element, in bytes.
pub const MAX_MARKUP: usize = 4096;
/// Largest snapshot accepted from a webview before the UI kernel scales it, in bytes.
pub const MAX_SNAPSHOT: usize = 64 << 20;
/// The script world automation runs in where the platform has isolated worlds.
pub const WORLD: &str = "kumikit";

/// Why an automation request failed. The code is what the UI kernel sees.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AutomateError {
    /// No element matches the selector.
    #[error("{0}")]
    NotFound(String),
    /// A bad selector, too long input, or an element that cannot take text.
    #[error("{0}")]
    Invalid(String),
    /// The page or the webview failed (a script error, an answer out of shape, no
    /// webview any more).
    #[error("{0}")]
    Page(String),
    /// The platform cannot do this.
    #[error("{0}")]
    Unsupported(String),
}

impl AutomateError {
    /// The stable error code for the UI kernel.
    pub fn code(&self) -> &'static str {
        match self {
            AutomateError::NotFound(_) => "not_found",
            AutomateError::Invalid(_) => "invalid",
            AutomateError::Page(_) => "page",
            AutomateError::Unsupported(_) => "unsupported",
        }
    }
}

/// One operation and its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Reads the page.
    Inspect,
    /// Clicks an element.
    Click {
        /// The element.
        selector: String,
    },
    /// Types into an element.
    Type {
        /// The element.
        selector: String,
        /// The text.
        text: String,
    },
    /// Starts letting the user pick an element.
    Pick,
    /// Asks how a pick goes.
    Poll,
    /// Ends a pick.
    PickCancel,
}

fn check_selector(selector: &str) -> Result<(), AutomateError> {
    if selector.trim().is_empty() || selector.len() > MAX_SELECTOR {
        return Err(AutomateError::Invalid(format!(
            "a selector is 1 to {MAX_SELECTOR} bytes"
        )));
    }
    Ok(())
}

impl Op {
    /// Checks the plugin's data.
    pub fn checked(self) -> Result<Op, AutomateError> {
        match &self {
            Op::Click { selector } => check_selector(selector)?,
            Op::Type { selector, text } => {
                check_selector(selector)?;
                if text.len() > MAX_TYPED {
                    return Err(AutomateError::Invalid(format!(
                        "at most {} KiB of text can be typed",
                        MAX_TYPED / 1024
                    )));
                }
            }
            _ => {}
        }
        Ok(self)
    }

    fn name_and_args(&self) -> (&'static str, Value) {
        match self {
            Op::Inspect => ("inspect", json!({})),
            Op::Click { selector } => ("click", json!({ "selector": selector })),
            Op::Type { selector, text } => ("type", json!({ "selector": selector, "text": text })),
            Op::Pick => ("pick", json!({})),
            Op::Poll => ("poll", json!({})),
            Op::PickCancel => ("pick_cancel", json!({})),
        }
    }

    /// The script that runs this operation. The data goes in as JSON literals, so no
    /// value a plugin passes is ever parsed as code.
    pub fn script(&self) -> String {
        let (op, args) = self.name_and_args();
        // Serializing a `&str` and a `Value` cannot fail.
        let op = Value::String(op.into()).to_string();
        format!("{}({op}, {args})", PAGE.trim_end())
    }
}

/// Cuts `s` to at most `max` bytes on a character boundary.
fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// Reads the script's `{"ok": …}` or `{"error": …}` answer.
pub fn answer(raw: &str) -> Result<Value, AutomateError> {
    if raw.len() > MAX_ANSWER {
        return Err(AutomateError::Page("the page answered too much".into()));
    }
    let v: Value = serde_json::from_str(raw)
        .map_err(|_| AutomateError::Page("the page did not answer".into()))?;
    if let Some(code) = v.get("error").and_then(Value::as_str) {
        let message = cut(
            v.get("message")
                .and_then(Value::as_str)
                .unwrap_or("the page failed")
                .to_owned(),
            MAX_NAME * 4,
        );
        return Err(match code {
            "not_found" => AutomateError::NotFound(message),
            "invalid" => AutomateError::Invalid(message),
            _ => AutomateError::Page(message),
        });
    }
    v.get("ok")
        .cloned()
        .ok_or_else(|| AutomateError::Page("the page did not answer".into()))
}

/// An interactive element of a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageElement {
    /// A selector that matches only it.
    pub selector: String,
    /// Its ARIA role.
    pub role: String,
    /// Its accessible name.
    pub name: String,
    /// Its tag.
    pub tag: String,
}

/// What `inspect` reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageInfo {
    /// The page's URL.
    pub url: String,
    /// Its title.
    pub title: String,
    /// Its visible text.
    pub text: String,
    /// Its interactive elements.
    pub elements: Vec<PageElement>,
}

impl PageInfo {
    /// Reads `inspect`'s value and applies the limits.
    pub fn from_value(v: Value) -> Result<PageInfo, AutomateError> {
        let info: PageInfo = serde_json::from_value(v)
            .map_err(|_| AutomateError::Page("the page answered out of shape".into()))?;
        Ok(PageInfo {
            url: cut(info.url, crate::webview::MAX_URL),
            title: cut(info.title, MAX_NAME * 4),
            text: cut(info.text, MAX_TEXT),
            elements: info
                .elements
                .into_iter()
                .filter(|e| !e.selector.is_empty() && e.selector.len() <= MAX_SELECTOR)
                .take(MAX_ELEMENTS)
                .map(|e| PageElement {
                    selector: e.selector,
                    role: cut(e.role, MAX_NAME),
                    name: cut(e.name, MAX_NAME),
                    tag: cut(e.tag, MAX_NAME),
                })
                .collect(),
        })
    }
}

/// Where an element is, in the page's viewport.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

/// An element the user picked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PickedElement {
    /// The page's URL.
    pub url: String,
    /// Its title.
    pub title: String,
    /// A selector that matches only the element.
    pub selector: String,
    /// Its tag.
    pub tag: String,
    /// Its text.
    pub text: String,
    /// Its markup without scripts or form values.
    pub markup: String,
    /// Where it is.
    pub bounds: Rect,
}

impl PickedElement {
    fn from_value(v: Value) -> Result<PickedElement, AutomateError> {
        let p: PickedElement = serde_json::from_value(v)
            .map_err(|_| AutomateError::Page("the page answered out of shape".into()))?;
        let b = p.bounds;
        if ![b.x, b.y, b.width, b.height].iter().all(|n| n.is_finite()) {
            return Err(AutomateError::Page("the page answered out of shape".into()));
        }
        Ok(PickedElement {
            url: cut(p.url, crate::webview::MAX_URL),
            title: cut(p.title, MAX_NAME * 4),
            selector: cut(p.selector, MAX_SELECTOR),
            tag: cut(p.tag, MAX_NAME),
            text: cut(p.text, MAX_PICK_TEXT),
            markup: cut(p.markup, MAX_MARKUP),
            bounds: b,
        })
    }
}

/// How a pick goes, from `poll`.
#[derive(Debug, Clone, PartialEq)]
pub enum PickState {
    /// The user is still picking.
    Picking,
    /// The user picked this element.
    Picked(PickedElement),
    /// The user cancelled, or the page changed.
    Ended,
}

impl PickState {
    /// Reads `poll`'s value.
    pub fn from_value(v: Value) -> Result<PickState, AutomateError> {
        match v.get("state").and_then(Value::as_str) {
            Some("picking") => Ok(PickState::Picking),
            Some("picked") => Ok(PickState::Picked(PickedElement::from_value(
                v.get("element").cloned().unwrap_or(Value::Null),
            )?)),
            Some("ended") => Ok(PickState::Ended),
            _ => Err(AutomateError::Page("the page answered out of shape".into())),
        }
    }
}

/// A PNG of a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    /// Base64 of the PNG.
    pub data: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

impl Snapshot {
    /// Checks that `png` is a PNG within the limit and reads its size.
    pub fn from_png(png: &[u8]) -> Result<Snapshot, AutomateError> {
        use base64::Engine as _;
        if png.len() > MAX_SNAPSHOT {
            return Err(AutomateError::Page("the snapshot is too large".into()));
        }
        // The signature, then the IHDR chunk: length, type, width, height.
        let header = png
            .get(..24)
            .filter(|h| h[..8] == PNG_SIGNATURE && &h[12..16] == b"IHDR");
        let Some(h) = header else {
            return Err(AutomateError::Page("the snapshot is not a PNG".into()));
        };
        let width = u32::from_be_bytes([h[16], h[17], h[18], h[19]]);
        let height = u32::from_be_bytes([h[20], h[21], h[22], h[23]]);
        Ok(Snapshot {
            data: base64::engine::general_purpose::STANDARD.encode(png),
            width,
            height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_data_goes_in_as_json_never_as_code() {
        let s = Op::Type {
            selector: "input[name=\"q\"]".into(),
            text: "\"); alert(1); (\"\n</script>\u{2028}".into(),
        }
        .script();
        assert!(s.starts_with("// Page automation"));
        let call = s.rsplit_once("})(").unwrap().1;
        let args = call
            .strip_prefix("\"type\", ")
            .unwrap()
            .strip_suffix(')')
            .unwrap();
        // The JSON literal parses back to exactly what the plugin passed.
        let args: Value = serde_json::from_str(args).unwrap();
        assert_eq!(args["selector"], "input[name=\"q\"]");
        assert_eq!(args["text"], "\"); alert(1); (\"\n</script>\u{2028}");
    }

    #[test]
    fn plugin_data_is_checked() {
        assert!(
            Op::Click {
                selector: " ".into()
            }
            .checked()
            .is_err()
        );
        assert!(
            Op::Click {
                selector: "a".repeat(MAX_SELECTOR + 1)
            }
            .checked()
            .is_err()
        );
        let long = Op::Type {
            selector: "#q".into(),
            text: "x".repeat(MAX_TYPED + 1),
        };
        assert_eq!(long.checked().unwrap_err().code(), "invalid");
        assert!(
            Op::Click {
                selector: "#ok".into()
            }
            .checked()
            .is_ok()
        );
    }

    #[test]
    fn answers_map_to_errors_by_code() {
        assert_eq!(answer(r#"{"ok":null}"#).unwrap(), Value::Null);
        let e = answer(r#"{"error":"not_found","message":"no element matches #x"}"#).unwrap_err();
        assert_eq!(
            (e.code(), e.to_string().as_str()),
            ("not_found", "no element matches #x")
        );
        assert_eq!(
            answer(r#"{"error":"invalid","message":"m"}"#)
                .unwrap_err()
                .code(),
            "invalid"
        );
        assert_eq!(answer(r#"{"error":"weird"}"#).unwrap_err().code(), "page");
        assert_eq!(answer("not json").unwrap_err().code(), "page");
        assert_eq!(answer("{}").unwrap_err().code(), "page");
        let huge = format!("{{\"ok\":\"{}\"}}", "x".repeat(MAX_ANSWER));
        assert_eq!(answer(&huge).unwrap_err().code(), "page");
    }

    #[test]
    fn inspect_answers_are_cut_to_the_limits() {
        let element = |i: usize| json!({ "selector": format!("#e{i}"), "role": "button", "name": "é".repeat(300), "tag": "button" });
        let mut elements: Vec<Value> = (0..250).map(element).collect();
        elements.insert(0, json!({ "selector": "a".repeat(MAX_SELECTOR + 1), "role": "link", "name": "", "tag": "a" }));
        let v = json!({ "url": "https://example.com/", "title": "T", "text": "ü".repeat(MAX_TEXT), "elements": elements });
        let info = PageInfo::from_value(v).unwrap();
        assert!(info.text.len() <= MAX_TEXT && info.text.chars().all(|c| c == 'ü'));
        assert_eq!(info.elements.len(), MAX_ELEMENTS);
        assert_eq!(
            info.elements[0].selector, "#e0",
            "a too long selector is left out"
        );
        assert!(info.elements[0].name.len() <= 256);
        assert!(PageInfo::from_value(json!({ "url": 1 })).is_err());
    }

    #[test]
    fn picks_are_read_and_cut() {
        assert_eq!(
            PickState::from_value(json!({ "state": "picking" })).unwrap(),
            PickState::Picking
        );
        assert_eq!(
            PickState::from_value(json!({ "state": "ended" })).unwrap(),
            PickState::Ended
        );
        let el = json!({
            "url": "https://example.com/", "title": "T", "selector": "#a", "tag": "a",
            "text": "x".repeat(5000), "markup": "<a>".repeat(5000),
            "bounds": { "x": 1.0, "y": 2.0, "width": 3.0, "height": 4.0 }
        });
        let PickState::Picked(p) =
            PickState::from_value(json!({ "state": "picked", "element": el })).unwrap()
        else {
            panic!("expected a pick");
        };
        assert_eq!((p.text.len(), p.markup.len()), (MAX_PICK_TEXT, MAX_MARKUP));
        assert!(PickState::from_value(json!({ "state": "picked" })).is_err());
        assert!(PickState::from_value(json!({ "state": "?" })).is_err());
    }

    #[test]
    fn snapshots_must_be_pngs_and_carry_their_size() {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let s = Snapshot::from_png(&png).unwrap();
        assert_eq!((s.width, s.height), (800, 600));
        assert!(s.data.starts_with("iVBORw0KGgo"));
        assert!(Snapshot::from_png(b"GIF89a.................").is_err());
        assert!(Snapshot::from_png(&png[..20]).is_err());
    }
}
