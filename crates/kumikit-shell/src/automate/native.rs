//! Running the page script and taking snapshots in a child webview, per platform
//! (ADR 0051). Tauri's own `eval` returns nothing, so the platform webview is reached
//! through `with_webview`, which runs on the main thread:
//!
//! - WebKitGTK: `webkit_web_view_evaluate_javascript` in the `kumikit` script world, and
//!   `webkit_web_view_get_snapshot` of the visible region, written as PNG by cairo.
//! - WKWebView: `evaluateJavaScript:inFrame:inContentWorld:completionHandler:` in the
//!   `kumikit` content world, and `takeSnapshotWithConfiguration:` turned into PNG.
//! - WebView2: `ExecuteScript` (the page's own world: WebView2 has no isolated world for
//!   it) with its JSON result decoded, and `CapturePreview` as PNG.
//!
//! The isolated worlds keep the page's scripts from seeing or replacing the automation
//! script's functions; the DOM is shared either way.

use std::time::Duration;

use tokio::sync::oneshot;

use kumikit_shell::automate::AutomateError;

/// How long a webview has to answer; a safety net for a webview that never calls back.
const ANSWER_TIME: Duration = Duration::from_secs(15);

type Tx<T> = oneshot::Sender<Result<T, AutomateError>>;

async fn wait<T>(rx: oneshot::Receiver<Result<T, AutomateError>>) -> Result<T, AutomateError> {
    match tokio::time::timeout(ANSWER_TIME, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => Err(AutomateError::Page(
            "the page closed before it answered".into(),
        )),
        Err(_) => Err(AutomateError::Page(
            "the page did not answer in time".into(),
        )),
    }
}

fn webview_gone(e: tauri::Error) -> AutomateError {
    AutomateError::Page(e.to_string())
}

/// Runs `script` in the webview and returns the string it evaluates to.
pub async fn evaluate(webview: &tauri::Webview, script: String) -> Result<String, AutomateError> {
    let (tx, rx) = oneshot::channel();
    webview
        .with_webview(move |pw| imp::evaluate(pw, script, tx))
        .map_err(webview_gone)?;
    wait(rx).await
}

/// A PNG of the visible page.
pub async fn snapshot(webview: &tauri::Webview) -> Result<Vec<u8>, AutomateError> {
    let (tx, rx) = oneshot::channel();
    webview
        .with_webview(move |pw| imp::snapshot(pw, tx))
        .map_err(webview_gone)?;
    wait(rx).await
}

#[cfg(target_os = "linux")]
mod imp {
    use javascriptcore::ValueExt as _;
    use tauri::webview::PlatformWebview;
    use webkit2gtk::gio::Cancellable;
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt as _};

    use super::{AutomateError, Tx};
    use kumikit_shell::automate::{MAX_SNAPSHOT, WORLD};

    pub fn evaluate(pw: PlatformWebview, script: String, tx: Tx<String>) {
        pw.inner().evaluate_javascript(
            &script,
            Some(WORLD),
            None,
            None::<&Cancellable>,
            move |r| {
                let out = r
                    .map(|v| v.to_str().to_string())
                    .map_err(|e| AutomateError::Page(format!("the page script failed: {e}")));
                let _ = tx.send(out);
            },
        );
    }

    pub fn snapshot(pw: PlatformWebview, tx: Tx<Vec<u8>>) {
        pw.inner().snapshot(
            SnapshotRegion::Visible,
            SnapshotOptions::NONE,
            None::<&Cancellable>,
            move |r| {
                let out = r
                    .map_err(|e| AutomateError::Page(format!("no snapshot: {e}")))
                    .and_then(|surface| {
                        let image = cairo::ImageSurface::try_from(surface)
                            .map_err(|_| AutomateError::Page("no snapshot".into()))?;
                        let mut png = Vec::new();
                        image
                            .write_to_png(&mut png)
                            .map_err(|e| AutomateError::Page(format!("no snapshot: {e}")))?;
                        if png.len() > MAX_SNAPSHOT {
                            return Err(AutomateError::Page("the snapshot is too large".into()));
                        }
                        Ok(png)
                    });
                let _ = tx.send(out);
            },
        );
    }
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp {
    use std::cell::Cell;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSString};
    use objc2_web_kit::{WKContentWorld, WKWebView};
    use tauri::webview::PlatformWebview;

    use super::{AutomateError, Tx};
    use kumikit_shell::automate::{MAX_SNAPSHOT, WORLD};

    fn failed(error: *mut NSError, what: &str) -> AutomateError {
        // SAFETY: WebKit passes either null or a valid NSError for the call's duration.
        match unsafe { error.as_ref() } {
            Some(e) => AutomateError::Page(format!("{what}: {}", e.localizedDescription())),
            None => AutomateError::Page(what.into()),
        }
    }

    /// The WKWebView behind Tauri's handle.
    fn webview(pw: &PlatformWebview) -> &WKWebView {
        // SAFETY: on macOS, `inner` is the WKWebView Tauri created; it lives as long as
        // the closure `with_webview` runs this in.
        unsafe { &*pw.inner().cast::<WKWebView>() }
    }

    pub fn evaluate(pw: PlatformWebview, script: String, tx: Tx<String>) {
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = tx.send(Err(AutomateError::Page("not on the main thread".into())));
            return;
        };
        // SAFETY: called on the main thread with a valid name.
        let world = unsafe { WKContentWorld::worldWithName(&NSString::from_str(WORLD), mtm) };
        // The handler is `Fn`; it is called once.
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
            let Some(tx) = tx.take() else { return };
            // SAFETY: WebKit passes either null or a valid object for the call's duration.
            let text = unsafe { result.as_ref() }
                .and_then(|o| o.downcast_ref::<NSString>())
                .map(|s| s.to_string());
            let _ = tx.send(text.ok_or_else(|| failed(error, "the page script failed")));
        });
        // SAFETY: a valid script, the main frame, a valid world and a handler of the
        // signature WebKit expects.
        unsafe {
            webview(&pw).evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(&script),
                None,
                &world,
                Some(&done),
            );
        }
    }

    fn png(image: &NSImage) -> Result<Vec<u8>, AutomateError> {
        let none = || AutomateError::Page("no snapshot".into());
        let tiff = image.TIFFRepresentation().ok_or_else(none)?;
        let rep = NSBitmapImageRep::imageRepWithData(&tiff).ok_or_else(none)?;
        // SAFETY: an empty property dictionary of the declared types.
        let data = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        }
        .ok_or_else(none)?;
        if data.length() > MAX_SNAPSHOT {
            return Err(AutomateError::Page("the snapshot is too large".into()));
        }
        Ok(data.to_vec())
    }

    pub fn snapshot(pw: PlatformWebview, tx: Tx<Vec<u8>>) {
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let Some(tx) = tx.take() else { return };
            // SAFETY: WebKit passes either null or a valid image for the call's duration.
            let out = match unsafe { image.as_ref() } {
                Some(image) => png(image),
                None => Err(failed(error, "no snapshot")),
            };
            let _ = tx.send(out);
        });
        // SAFETY: no configuration (the visible page) and a handler of the expected type.
        unsafe { webview(&pw).takeSnapshotWithConfiguration_completionHandler(None, &done) };
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use tauri::webview::PlatformWebview;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, ICoreWebView2,
    };
    use webview2_com::{CapturePreviewCompletedHandler, ExecuteScriptCompletedHandler};
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
    use windows::core::HSTRING;

    use super::{AutomateError, Tx};
    use kumikit_shell::automate::MAX_SNAPSHOT;

    fn failed(e: windows::core::Error) -> AutomateError {
        AutomateError::Page(e.message())
    }

    fn core(pw: &PlatformWebview) -> Result<ICoreWebView2, AutomateError> {
        // SAFETY: a COM call on the controller Tauri owns, on its UI thread.
        unsafe { pw.controller().CoreWebView2() }.map_err(failed)
    }

    pub fn evaluate(pw: PlatformWebview, script: String, tx: Tx<String>) {
        let core = match core(&pw) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |error, json| {
            // The result is JSON: the script's string, quoted; `null` when it threw.
            let out = error.map_err(failed).and_then(|()| {
                serde_json::from_str::<String>(&json)
                    .map_err(|_| AutomateError::Page("the page script failed".into()))
            });
            let _ = tx.send(out);
            Ok(())
        }));
        // SAFETY: a valid script and handler, on the UI thread. On failure the handler is
        // released unsent and the waiting side reports it.
        let _ = unsafe { core.ExecuteScript(&HSTRING::from(script), &handler) };
    }

    fn read(stream: &IStream) -> Result<Vec<u8>, AutomateError> {
        let mut stat = STATSTG::default();
        // SAFETY: COM calls on a live memory stream with valid out pointers.
        unsafe {
            stream.Stat(&mut stat, STATFLAG_NONAME).map_err(failed)?;
            let len = usize::try_from(stat.cbSize).unwrap_or(usize::MAX);
            if len > MAX_SNAPSHOT {
                return Err(AutomateError::Page("the snapshot is too large".into()));
            }
            stream.Seek(0, STREAM_SEEK_SET, None).map_err(failed)?;
            let mut buf = vec![0u8; len];
            let mut got = 0u32;
            // `len` is at most MAX_SNAPSHOT, which fits in u32.
            stream
                .Read(buf.as_mut_ptr().cast(), len as u32, Some(&mut got))
                .ok()
                .map_err(failed)?;
            buf.truncate(got as usize);
            Ok(buf)
        }
    }

    pub fn snapshot(pw: PlatformWebview, tx: Tx<Vec<u8>>) {
        let started = core(&pw).and_then(|core| {
            // SAFETY: a memory stream released with its last reference.
            let stream =
                unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }.map_err(failed)?;
            Ok((core, stream))
        });
        let (core, stream) = match started {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        let written = stream.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |error| {
            let _ = tx.send(error.map_err(failed).and_then(|()| read(&written)));
            Ok(())
        }));
        // SAFETY: a valid stream and handler, on the UI thread.
        let _ = unsafe {
            core.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            )
        };
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    use tauri::webview::PlatformWebview;

    use super::{AutomateError, Tx};

    fn unsupported() -> AutomateError {
        AutomateError::Unsupported("page automation is not available on this platform".into())
    }

    pub fn evaluate(_: PlatformWebview, _: String, tx: Tx<String>) {
        let _ = tx.send(Err(unsupported()));
    }

    pub fn snapshot(_: PlatformWebview, tx: Tx<Vec<u8>>) {
        let _ = tx.send(Err(unsupported()));
    }
}
