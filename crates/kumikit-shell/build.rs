fn main() {
    // The desktop's own release version (ADR 0053): `KUMIKIT_RELEASE_VERSION` without a
    // leading `v`, else the crate version. The core it starts has its own.
    println!("cargo:rerun-if-env-changed=KUMIKIT_RELEASE_VERSION");
    let raw = std::env::var("KUMIKIT_RELEASE_VERSION").unwrap_or_default();
    let trimmed = raw.trim();
    let version = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let version = if version.is_empty() {
        env!("CARGO_PKG_VERSION")
    } else {
        version
    };
    println!("cargo:rustc-env=KUMIKIT_DESKTOP_VERSION={version}");
    // Declaring the app's commands makes Tauri require a capability for each, so only
    // the windows `capabilities/` names can call them (ADR 0013).
    let manifest = tauri_build::AppManifest::new().commands(&[
        "bridge_connect",
        "bridge_send",
        "bridge_close",
        "client_plugins_list",
        "client_plugins_install",
        "client_plugins_remove",
        "client_plugins_install_registry",
        "client_plugins_updates",
        "client_plugins_update",
        "client_registry_search",
        "client_registries_get",
        "client_registries_set",
        "client_lock",
        "profiles_list",
        "profile_probe",
        "profile_pair",
        "profile_add_ssh",
        "profile_update_ssh",
        "profile_add_wsl",
        "profile_update_wsl",
        "profile_remove",
        "ssh_probe",
        "ssh_sync",
        "wsl_distros",
        "wsl_probe",
        "wsl_sync",
        "app_update_info",
        "app_update_check",
        "app_update_download",
        "app_update_apply",
        "window_chrome",
        "pick_attachments",
        "open_external",
        "proxy_listen",
        "proxy_close",
        "webview_create",
        "webview_set_bounds",
        "webview_navigate",
        "webview_action",
        "webview_inspect",
        "webview_click",
        "webview_type",
        "webview_pick",
        "webview_pick_cancel",
        "webview_snapshot",
        "test_report",
    ]);
    if let Err(e) = tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)) {
        panic!("tauri build failed: {e:#}");
    }
}
