//! Plugins' child webviews on Linux (ADR 0042). Tauri packs a window's child webviews
//! into the window's vertical box, next to the app's own webview, and cannot place them.
//! At startup the app's webview is wrapped in a `gtk::Overlay`; each plugin webview is
//! moved into that overlay and placed with its start and top margins and a size request.
//! Every overlay child has its own window the size of its rectangle, so the app's page
//! keeps receiving input everywhere else. Only on the GTK main thread.

use std::cell::RefCell;

use gtk::prelude::*;

thread_local! {
    static OVERLAY: RefCell<Option<gtk::Overlay>> = const { RefCell::new(None) };
}

/// Wraps the app's webview (the only child of the window's box) in an overlay.
pub fn install(vbox: &gtk::Box) {
    let children = vbox.children();
    let [main] = children.as_slice() else {
        // Not the layout this was written for: leave it; plugin pages will stack.
        return;
    };
    let overlay = gtk::Overlay::new();
    vbox.remove(main);
    overlay.add(main);
    vbox.pack_start(&overlay, true, true, 0);
    overlay.show_all();
    OVERLAY.with(|o| *o.borrow_mut() = Some(overlay));
}

/// Moves a plugin webview from the window's box into the overlay, over `(x, y, w, h)`.
pub fn adopt(webview: &webkit2gtk::WebView, x: f64, y: f64, w: f64, h: f64) {
    OVERLAY.with(|o| {
        let Some(overlay) = o.borrow().clone() else {
            return;
        };
        if let Some(parent) = webview.parent()
            && let Ok(container) = parent.downcast::<gtk::Container>()
        {
            container.remove(webview);
        }
        webview.set_halign(gtk::Align::Start);
        webview.set_valign(gtk::Align::Start);
        overlay.add_overlay(webview);
        place(webview, x, y, w, h);
        webview.show();
    });
}

/// Places a plugin webview in the overlay.
pub fn place(webview: &webkit2gtk::WebView, x: f64, y: f64, w: f64, h: f64) {
    // GTK works in logical pixels, as the bounds are; whole pixels after `Bounds::checked`.
    let px = |v: f64| v.clamp(0.0, i32::MAX as f64) as i32;
    webview.set_margin_start(px(x));
    webview.set_margin_top(px(y));
    webview.set_size_request(px(w).max(1), px(h).max(1));
}
