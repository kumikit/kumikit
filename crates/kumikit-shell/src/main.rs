//! The desktop app: one window around the UI kernel. All logic is in the library; this
//! file wires it into Tauri.

// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
#[path = "gtk_layer.rs"]
mod gtk_layer;

#[path = "automate/native.rs"]
mod automate_native;

use std::borrow::Cow;
use std::path::PathBuf;

use kumikit_protocol::local::Platform;
use kumikit_shell::assets::{self, APP_SCHEME, Asset, PLUGIN_SCHEME, SchemeForm};
use kumikit_shell::automate::{self, AutomateError, Op, PageInfo, PickState, Snapshot};
use kumikit_shell::bridge::{Bridge, Incoming};
use kumikit_shell::chrome::WindowChrome;
use kumikit_shell::client_registry::{
    ClientError, ClientRef, ClientRegistry, ClientResult, ClientUpdate,
};
use kumikit_shell::connections::{
    CommandError, Connections, Keepalive, PairRequest, Removed, SshRequest, SshUpdateRequest,
    WslRequest, WslUpdateRequest,
};
use kumikit_shell::local::{self, LocalConnectGate, LocalCore};
use kumikit_shell::profiles::{LOCAL, ProfileInfo, Profiles};
use kumikit_shell::proxy::LocalProxies;
use kumikit_shell::secrets::TokenStore;
use kumikit_shell::ssh_install::{
    self, SshProbeResult, SshSyncResult, SshTargetRequest, WslTargetRequest,
};
use kumikit_shell::store::{Entry, Store};
use kumikit_shell::updater::{
    AppUpdater, UpdateApplyRequest, UpdateApplyResult, UpdateCheckResult, UpdateDownloadResult,
    UpdateInfo,
};
use kumikit_shell::webview::{self as plugin_web, Bounds, WebviewEvent, Webviews};
use tauri::http::{Request, Response};
use tauri::ipc::Channel;
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, State, WebviewUrl, WebviewWindowBuilder,
};

/// What the commands share.
struct Shell {
    bridge: Bridge,
    local: LocalCore,
    local_gate: LocalConnectGate,
    store: Store,
    /// UI plugins and themes from registries.
    registry: ClientRegistry,
    /// Remote profiles.
    connections: Connections,
    /// Signed application updates and release client.
    updater: AppUpdater,
    /// Desktop window chrome metadata (borderless, macOS overlay, tiling WM detection).
    chrome: WindowChrome,
    /// Client data directory (for remote SSH archive cache).
    client_dir: PathBuf,
    /// The UI kernel's files.
    ui: PathBuf,
    /// Plugins' child webviews (ADR 0042).
    webviews: Webviews,
    /// Their event channels and picks (ADR 0051).
    automation: Automation,
    /// Local ends of port proxies (ADR 0042).
    proxies: LocalProxies,
    /// The profile of each bridge connection, for port proxies.
    conn_profiles: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl Shell {
    fn conn_profiles(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, String>> {
        // The map stays consistent even if a holder panicked.
        self.conn_profiles.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Who a response is for.
enum Served {
    /// The UI kernel's own files.
    App,
    /// An inline UI plugin or a theme: imported from the app origin.
    Plugin,
    /// A sandboxed panel's files, with that panel's CSP. The panel's document has an
    /// opaque origin, so its module scripts are fetched with `Origin: null`.
    Panel(String),
}

fn respond(
    asset: Asset,
    form: SchemeForm,
    served: Served,
    request_origin: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let csp = match &served {
        Served::Panel(csp) => csp.clone(),
        Served::App | Served::Plugin => assets::csp(form),
    };
    let body = if matches!(served, Served::Panel(_))
        && form == SchemeForm::Native
        && asset.status == 200
        && asset.content_type.starts_with("text/html")
    {
        assets::panel_html_crossorigin(&asset.body)
    } else {
        asset.body
    };
    let mut builder = Response::builder()
        .status(asset.status)
        .header("Content-Type", asset.content_type)
        .header("Content-Security-Policy", csp)
        .header("X-Content-Type-Options", "nosniff");
    match served {
        Served::App => {}
        // Plugin modules are imported from the app origin.
        Served::Plugin => {
            builder = builder.header("Access-Control-Allow-Origin", form.origin(APP_SCHEME));
        }
        Served::Panel(_) => {
            builder = builder
                .header(
                    "Access-Control-Allow-Origin",
                    assets::panel_allow_origin(form, request_origin),
                )
                .header("Vary", "Origin");
        }
    }
    builder
        .body(Cow::Owned(body))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// Opens a connection to a profile's core.
#[tauri::command]
async fn bridge_connect(
    shell: State<'_, Shell>,
    profile: String,
    channel: Channel<Incoming>,
) -> Result<String, CommandError> {
    // A closed channel means the page went away; the connection closes with it.
    let sink = move |m| {
        let _ = channel.send(m);
    };
    if profile != LOCAL {
        let id = shell
            .connections
            .connect(&shell.bridge, &profile, sink)
            .await?;
        shell.conn_profiles().insert(id.clone(), profile);
        return Ok(id);
    }
    let started = shell
        .local_gate
        .connect_or_start(&shell.local)
        .await
        .map_err(|e| CommandError::new("unreachable", e.to_string()))?;
    #[cfg(feature = "test-hooks")]
    {
        #[allow(clippy::print_stdout)]
        {
            println!("ui-connected");
        }
    }
    let stderr = started.stderr;
    let id = shell.bridge.attach_halves(
        started.stdout,
        started.stdin,
        sink,
        move |reason| async move { stderr.explain_local(reason).await },
    );
    shell.conn_profiles().insert(id.clone(), LOCAL.to_owned());
    Ok(id)
}

/// The profiles the webview may connect to: names, labels and kinds only.
#[tauri::command]
fn profiles_list(shell: State<'_, Shell>) -> Result<Vec<ProfileInfo>, CommandError> {
    shell.connections.list()
}

/// The certificate fingerprint of the core at an address; sends nothing to it.
#[tauri::command]
async fn profile_probe(shell: State<'_, Shell>, address: String) -> Result<String, CommandError> {
    shell.connections.probe(&address).await
}

/// Pairs with a core, pinned to the fingerprint the user confirmed, and saves it.
#[tauri::command]
async fn profile_pair(
    shell: State<'_, Shell>,
    request: PairRequest,
) -> Result<ProfileInfo, CommandError> {
    shell.connections.pair(request).await
}

/// Adds a core reached through `ssh`.
#[tauri::command]
async fn profile_add_ssh(
    shell: State<'_, Shell>,
    request: SshRequest,
) -> Result<ProfileInfo, CommandError> {
    shell.connections.add_ssh(request).await
}

/// Updates an SSH profile's auto-sync preference.
#[tauri::command]
fn profile_update_ssh(
    shell: State<'_, Shell>,
    request: SshUpdateRequest,
) -> Result<ProfileInfo, CommandError> {
    shell.connections.update_ssh(request)
}

#[cfg(not(windows))]
fn wsl_unsupported() -> CommandError {
    CommandError::new(
        "unsupported",
        "WSL connections are only available on Windows",
    )
}

/// Lists installed WSL distributions on Windows.
#[tauri::command]
async fn wsl_distros(shell: State<'_, Shell>) -> Result<Vec<String>, CommandError> {
    #[cfg(windows)]
    {
        shell.connections.list_wsl_distros().await
    }
    #[cfg(not(windows))]
    {
        let _ = shell;
        Err(wsl_unsupported())
    }
}

/// Adds a core reached directly inside a WSL distribution on Windows.
#[tauri::command]
async fn profile_add_wsl(
    shell: State<'_, Shell>,
    request: WslRequest,
) -> Result<ProfileInfo, CommandError> {
    #[cfg(windows)]
    {
        shell.connections.add_wsl(request).await
    }
    #[cfg(not(windows))]
    {
        let _ = (shell, request);
        Err(wsl_unsupported())
    }
}

/// Updates a WSL profile's auto-sync preference on Windows.
#[tauri::command]
fn profile_update_wsl(
    shell: State<'_, Shell>,
    request: WslUpdateRequest,
) -> Result<ProfileInfo, CommandError> {
    #[cfg(windows)]
    {
        shell.connections.update_wsl(request)
    }
    #[cfg(not(windows))]
    {
        let _ = (shell, request);
        Err(wsl_unsupported())
    }
}

/// Inspects a WSL distribution's OS, architecture, and installed `kumikit` version on Windows.
#[tauri::command]
async fn wsl_probe(
    shell: State<'_, Shell>,
    request: WslTargetRequest,
) -> Result<SshProbeResult, CommandError> {
    #[cfg(windows)]
    {
        shell
            .local_gate
            .ensure_installed(&shell.local)
            .await
            .map_err(|e| CommandError::new("unavailable", e.to_string()))?;
        ssh_install::probe_wsl(
            &shell.local.core_bin,
            &shell.connections.wsl,
            &shell.connections.profiles,
            &request,
        )
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = (shell, request);
        Err(wsl_unsupported())
    }
}

/// Installs the local core's version inside a WSL distribution on Windows.
#[tauri::command]
async fn wsl_sync(
    shell: State<'_, Shell>,
    request: WslTargetRequest,
) -> Result<SshSyncResult, CommandError> {
    #[cfg(windows)]
    {
        shell
            .local_gate
            .ensure_installed(&shell.local)
            .await
            .map_err(|e| CommandError::new("unavailable", e.to_string()))?;
        ssh_install::sync_wsl(
            &shell.local.core_bin,
            &shell.connections.wsl,
            &shell.connections.profiles,
            &shell.client_dir,
            &request,
        )
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = (shell, request);
        Err(wsl_unsupported())
    }
}

/// Inspects a remote SSH host's OS, architecture, and installed `kumikit` version.
#[tauri::command]
async fn ssh_probe(
    shell: State<'_, Shell>,
    request: SshTargetRequest,
) -> Result<SshProbeResult, CommandError> {
    shell
        .local_gate
        .ensure_installed(&shell.local)
        .await
        .map_err(|e| CommandError::new("unavailable", e.to_string()))?;
    ssh_install::probe(
        &shell.local.core_bin,
        &shell.connections.ssh,
        &shell.connections.profiles,
        &request,
    )
    .await
}

/// Installs the local core's version on an SSH host (`kumikit remote install`).
#[tauri::command]
async fn ssh_sync(
    shell: State<'_, Shell>,
    request: SshTargetRequest,
) -> Result<SshSyncResult, CommandError> {
    shell
        .local_gate
        .ensure_installed(&shell.local)
        .await
        .map_err(|e| CommandError::new("unavailable", e.to_string()))?;
    ssh_install::sync(
        &shell.local.core_bin,
        &shell.connections.ssh,
        &shell.connections.profiles,
        &shell.client_dir,
        &request,
    )
    .await
}

/// Current desktop app version, install kind, and any staged update.
#[tauri::command]
fn app_update_info(shell: State<'_, Shell>) -> UpdateInfo {
    shell.updater.info()
}

/// Checks the signed release manifest of `channel` (`stable` or `nightly`; default: the
/// last one checked, else this build's channel) for a newer Kumikit version.
#[tauri::command]
async fn app_update_check(
    shell: State<'_, Shell>,
    channel: Option<String>,
) -> Result<UpdateCheckResult, CommandError> {
    shell
        .updater
        .check(kumikit_shell::updater::parse_channel(channel.as_deref())?)
        .await
}

/// Downloads and SHA-256-verifies the latest platform installer.
#[tauri::command]
async fn app_update_download(
    shell: State<'_, Shell>,
) -> Result<UpdateDownloadResult, CommandError> {
    shell.updater.download().await
}

/// Applies a verified staged desktop update. The local core keeps running: it is
/// installed apart from the app and updates itself.
#[tauri::command]
async fn app_update_apply(
    shell: State<'_, Shell>,
    request: UpdateApplyRequest,
) -> Result<UpdateApplyResult, CommandError> {
    shell.updater.apply(request).await
}

/// Window decoration and tiling WM metadata for the UI kernel's title bar.
#[tauri::command]
fn window_chrome(shell: State<'_, Shell>) -> WindowChrome {
    shell.chrome
}

/// Forgets a core (revoking this device there when it answers).
#[tauri::command]
async fn profile_remove(shell: State<'_, Shell>, name: String) -> Result<Removed, CommandError> {
    shell.connections.remove(&name).await
}

/// Sends one JSON-RPC message.
#[tauri::command]
async fn bridge_send(
    shell: State<'_, Shell>,
    connection: String,
    line: String,
) -> Result<(), String> {
    shell
        .bridge
        .send(&connection, line)
        .await
        .map_err(|e| e.to_string())
}

/// Closes a connection.
#[tauri::command]
fn bridge_close(shell: State<'_, Shell>, connection: String) -> bool {
    shell.conn_profiles().remove(&connection);
    shell.proxies.close_prefix(&format!("{connection}/"));
    shell.bridge.close(&connection)
}

/// Serves a port proxy the UI kernel opened with `proxy.open` on `connection` (ADR 0042);
/// returns the URL to load on this machine. Device tokens stay in the shell.
#[tauri::command]
async fn proxy_listen(
    shell: State<'_, Shell>,
    connection: String,
    id: String,
    port: u16,
    ticket: Option<String>,
) -> Result<String, CommandError> {
    let profile = shell
        .conn_profiles()
        .get(&connection)
        .cloned()
        .ok_or_else(|| CommandError::new("not_found", format!("no connection {connection}")))?;
    let target = shell
        .connections
        .proxy_target(&profile, &id, ticket.as_deref())?;
    shell
        .proxies
        .listen(format!("{connection}/{id}"), port, target)
        .await
        .map_err(|e| CommandError::new("internal", e.to_string()))
}

/// Stops serving a port proxy.
#[tauri::command]
fn proxy_close(shell: State<'_, Shell>, connection: String, id: String) -> bool {
    shell.proxies.close(&format!("{connection}/{id}"))
}

fn web_err(e: plugin_web::WebviewError) -> CommandError {
    let code = match e {
        plugin_web::WebviewError::Unknown(_) => "not_found",
        plugin_web::WebviewError::TooMany => "limit",
        _ => "invalid",
    };
    CommandError::new(code, e.to_string())
}

fn tauri_err(e: tauri::Error) -> CommandError {
    CommandError::new("internal", e.to_string())
}

/// A plugin's child webview by label; never the app's own.
fn plugin_webview(
    app: &AppHandle,
    shell: &Shell,
    label: &str,
) -> Result<tauri::Webview, CommandError> {
    shell.webviews.get(label).map_err(web_err)?;
    app.get_webview(label)
        .ok_or_else(|| CommandError::new("not_found", format!("no webview {label}")))
}

#[cfg(feature = "test-hooks")]
fn report_bounds(label: &str, b: Bounds) {
    #[allow(clippy::print_stdout)]
    {
        println!(
            "report webview-bounds {label} {} {} {} {}",
            b.x, b.y, b.width, b.height
        );
    }
}

/// Opens a page for a UI plugin granted `webview` in a child webview over `bounds`
/// (`ctx.ui.webview`, ADR 0042). The page gets no Kumikit IPC and its own data store;
/// what it does comes back on `events`.
#[tauri::command]
async fn webview_create(
    app: AppHandle,
    shell: State<'_, Shell>,
    plugin: String,
    url: String,
    bounds: Bounds,
    visible: bool,
    events: Channel<WebviewEvent>,
) -> Result<String, CommandError> {
    let url = plugin_web::check_url(&url).map_err(web_err)?;
    let bounds = bounds.checked().map_err(web_err)?;
    let label = shell.webviews.reserve(&plugin).map_err(web_err)?;
    let window = app
        .get_window("main")
        .ok_or_else(|| CommandError::new("internal", "the main window is gone"))?;
    shell
        .automation
        .events()
        .insert(label.clone(), events.clone());
    let nav = events.clone();
    let opened = events.clone();
    let loads = events.clone();
    let titles = events;
    let mut builder = WebviewBuilder::new(&label, WebviewUrl::External(url))
        .on_navigation(move |u| {
            let ok = plugin_web::allowed(u);
            if !ok {
                let _ = nav.send(WebviewEvent::Blocked { url: u.to_string() });
            }
            ok
        })
        .on_new_window(move |u, _| {
            let _ = opened.send(WebviewEvent::NewWindow { url: u.to_string() });
            NewWindowResponse::Deny
        })
        .on_page_load(move |_, payload| {
            let url = payload.url().to_string();
            let _ = loads.send(match payload.event() {
                PageLoadEvent::Started => WebviewEvent::Loading { url },
                PageLoadEvent::Finished => WebviewEvent::Loaded { url },
            });
        })
        .on_document_title_changed(move |_, title| {
            let _ = titles.send(WebviewEvent::Title { title });
        })
        // Downloads are not part of a plugin's page.
        .on_download(|_, _| false)
        .focused(false);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        builder = builder.data_store_identifier(plugin_web::data_store_id(&plugin));
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", windows)))]
    {
        builder = builder.data_directory(plugin_web::data_dir(&shell.client_dir, &plugin));
    }
    // WebView2 shares one browser process per storage folder, and refuses a second
    // webview in a folder with different browser arguments. Under msedgedriver the
    // folder is fixed for the whole process, so a page joins the app's with the same
    // arguments; otherwise each plugin gets its own folder.
    #[cfg(windows)]
    {
        if driven_webview2() {
            if let Some(args) = env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
                builder = builder.additional_browser_args(&args);
            }
        } else {
            builder = builder.data_directory(plugin_web::data_dir(&shell.client_dir, &plugin));
        }
    }
    let created = window.add_child(
        builder,
        LogicalPosition::new(bounds.x, bounds.y),
        LogicalSize::new(bounds.width, bounds.height),
    );
    let webview = match created {
        Ok(w) => w,
        Err(e) => {
            shell.webviews.remove(&label);
            shell.automation.forget(&label);
            return Err(tauri_err(e));
        }
    };
    // With a second webview in it, the window no longer sizes the app's own one.
    if let Some(main) = app.get_webview("main") {
        let _ = main.set_auto_resize(true);
    }
    #[cfg(target_os = "linux")]
    webview
        .with_webview(move |pw| {
            gtk_layer::adopt(&pw.inner(), bounds.x, bounds.y, bounds.width, bounds.height);
        })
        .map_err(tauri_err)?;
    if !visible {
        webview.hide().map_err(tauri_err)?;
    }
    #[cfg(feature = "test-hooks")]
    report_bounds(&label, bounds);
    Ok(label)
}

/// Moves and sizes a plugin's webview to follow its slot.
#[tauri::command]
fn webview_set_bounds(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
    bounds: Bounds,
) -> Result<(), CommandError> {
    let bounds = bounds.checked().map_err(web_err)?;
    let w = plugin_webview(&app, &shell, &label)?;
    #[cfg(target_os = "linux")]
    w.with_webview(move |pw| {
        gtk_layer::place(&pw.inner(), bounds.x, bounds.y, bounds.width, bounds.height);
    })
    .map_err(tauri_err)?;
    #[cfg(not(target_os = "linux"))]
    {
        w.set_position(LogicalPosition::new(bounds.x, bounds.y))
            .map_err(tauri_err)?;
        w.set_size(LogicalSize::new(bounds.width, bounds.height))
            .map_err(tauri_err)?;
    }
    #[cfg(feature = "test-hooks")]
    report_bounds(&label, bounds);
    Ok(())
}

/// Loads another page in a plugin's webview.
#[tauri::command]
fn webview_navigate(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
    url: String,
) -> Result<(), CommandError> {
    let url = plugin_web::check_url(&url).map_err(web_err)?;
    plugin_webview(&app, &shell, &label)?
        .navigate(url)
        .map_err(tauri_err)
}

/// Back, forward, reload, show, hide or close a plugin's webview.
#[tauri::command]
fn webview_action(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
    action: String,
) -> Result<(), CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    match action.as_str() {
        // The page's own history; nothing else is run in it.
        "back" => w.eval("history.back()"),
        "forward" => w.eval("history.forward()"),
        "reload" => w.reload(),
        "show" => w.show(),
        "hide" => w.hide(),
        "close" => {
            shell.webviews.remove(&label);
            shell.automation.forget(&label);
            #[cfg(feature = "test-hooks")]
            {
                #[allow(clippy::print_stdout)]
                {
                    println!("report webview-closed {label}");
                }
            }
            w.close()
        }
        other => {
            return Err(CommandError::new(
                "invalid",
                format!("unknown webview action {other}"),
            ));
        }
    }
    .map_err(tauri_err)
}

/// Each plugin webview's event channel and the pick going on in it (ADR 0051).
#[derive(Default)]
struct Automation {
    events: std::sync::Mutex<std::collections::HashMap<String, Channel<WebviewEvent>>>,
    /// The label's current pick; a new pick or a cancel replaces it, which stops the
    /// earlier pick's polling without a word.
    picks: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    next_pick: std::sync::atomic::AtomicU64,
}

impl Automation {
    fn events(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Channel<WebviewEvent>>> {
        // The map stays consistent even if a holder panicked.
        self.events.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn picks(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, u64>> {
        // The map stays consistent even if a holder panicked.
        self.picks.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Starts a new pick on `label`, replacing one going on; returns its number.
    fn start_pick(&self, label: &str) -> u64 {
        let n = self
            .next_pick
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.picks().insert(label.to_owned(), n);
        n
    }

    fn is_current(&self, label: &str, pick: u64) -> bool {
        self.picks().get(label) == Some(&pick)
    }

    /// Ends pick `pick` if it is still the current one; true if it was.
    fn end_pick(&self, label: &str, pick: u64) -> bool {
        let mut picks = self.picks();
        if picks.get(label) == Some(&pick) {
            picks.remove(label);
            true
        } else {
            false
        }
    }

    fn forget(&self, label: &str) {
        self.events().remove(label);
        self.picks().remove(label);
    }
}

/// How often a pick in progress is asked how it goes. Polling runs only while a pick is
/// on: the page has no channel back to the shell.
const PICK_POLL: std::time::Duration = std::time::Duration::from_millis(100);

fn automate_err(e: AutomateError) -> CommandError {
    CommandError::new(e.code(), e.to_string())
}

/// Runs one operation of the page script in a plugin's webview and reads its answer.
async fn automate_run(webview: &tauri::Webview, op: Op) -> Result<serde_json::Value, CommandError> {
    let op = op.checked().map_err(automate_err)?;
    let raw = automate_native::evaluate(webview, op.script())
        .await
        .map_err(automate_err)?;
    automate::answer(&raw).map_err(automate_err)
}

/// Reads the page in a plugin's webview: URL, title, visible text and interactive
/// elements (`WebviewHandle.inspect`, ADR 0051). The UI kernel calls this only for
/// plugins granted `automate`.
#[tauri::command]
async fn webview_inspect(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
) -> Result<PageInfo, CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    let v = automate_run(&w, Op::Inspect).await?;
    PageInfo::from_value(v).map_err(automate_err)
}

/// Clicks an element of the page in a plugin's webview.
#[tauri::command]
async fn webview_click(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
    selector: String,
) -> Result<(), CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    automate_run(&w, Op::Click { selector }).await.map(|_| ())
}

/// Types into an element of the page in a plugin's webview; never submits.
#[tauri::command]
async fn webview_type(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
    selector: String,
    text: String,
) -> Result<(), CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    automate_run(&w, Op::Type { selector, text })
        .await
        .map(|_| ())
}

/// Lets the user pick an element of the page in a plugin's webview. Returns once the
/// pick is on; the result comes as a `picked` or `pick_ended` event.
#[tauri::command]
async fn webview_pick(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
) -> Result<(), CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    let pick = shell.automation.start_pick(&label);
    if let Err(e) = automate_run(&w, Op::Pick).await {
        shell.automation.end_pick(&label, pick);
        return Err(e);
    }
    tauri::async_runtime::spawn(poll_pick(app.clone(), label, pick));
    Ok(())
}

async fn poll_pick(app: AppHandle, label: String, pick: u64) {
    let shell = app.state::<Shell>();
    let event = loop {
        tokio::time::sleep(PICK_POLL).await;
        if !shell.automation.is_current(&label, pick) {
            return;
        }
        let Some(w) = app.get_webview(&label) else {
            break WebviewEvent::PickEnded;
        };
        let state = automate_run(&w, Op::Poll)
            .await
            .and_then(|v| PickState::from_value(v).map_err(automate_err));
        match state {
            Ok(PickState::Picking) => continue,
            Ok(PickState::Picked(element)) => break WebviewEvent::Picked { element },
            Ok(PickState::Ended) | Err(_) => break WebviewEvent::PickEnded,
        }
    };
    // A pick replaced or cancelled meanwhile says nothing: its waiter is gone.
    if shell.automation.end_pick(&label, pick)
        && let Some(events) = shell.automation.events().get(&label)
    {
        let _ = events.send(event);
    }
}

/// Ends the pick going on in a plugin's webview, without an event.
#[tauri::command]
async fn webview_pick_cancel(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
) -> Result<(), CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    shell.automation.picks().remove(&label);
    automate_run(&w, Op::PickCancel).await.map(|_| ())
}

/// A PNG of the visible page in a plugin's webview, at the webview's pixel size; the UI
/// kernel scales it to the documented limits.
#[tauri::command]
async fn webview_snapshot(
    app: AppHandle,
    shell: State<'_, Shell>,
    label: String,
) -> Result<Snapshot, CommandError> {
    let w = plugin_webview(&app, &shell, &label)?;
    let png = automate_native::snapshot(&w).await.map_err(automate_err)?;
    Snapshot::from_png(&png).map_err(automate_err)
}

/// The UI plugins and themes on this client.
#[tauri::command]
async fn client_plugins_list(shell: State<'_, Shell>) -> Result<Vec<Entry>, String> {
    let store = shell.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.list())
        .await
        .map_err(|e| e.to_string())
}

/// Installs a UI plugin package or a plugin folder (with a `plugin.toml`); with `replace`,
/// over one installed earlier from a file or folder (ADR 0049).
#[tauri::command]
async fn client_plugins_install(
    shell: State<'_, Shell>,
    path: String,
    replace: Option<bool>,
) -> Result<Entry, String> {
    let store = shell.store.clone();
    let replace = replace.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || {
        store.install_local(std::path::Path::new(&path), replace)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Installs a UI plugin or theme from the client's registries.
#[tauri::command]
async fn client_plugins_install_registry(
    shell: State<'_, Shell>,
    plugin: ClientRef,
) -> Result<Entry, ClientError> {
    shell.registry.install(&plugin).await
}

/// UI plugins and themes the registries offer.
#[tauri::command]
async fn client_registry_search(
    shell: State<'_, Shell>,
    query: String,
    refresh: bool,
) -> Result<Vec<ClientResult>, ClientError> {
    shell.registry.search(&query, refresh).await
}

/// The client's registries, in order.
#[tauri::command]
async fn client_registries_get(shell: State<'_, Shell>) -> Result<Vec<String>, ClientError> {
    shell.registry.registries().await
}

/// Replaces the client's registries.
#[tauri::command]
async fn client_registries_set(
    shell: State<'_, Shell>,
    urls: Vec<String>,
) -> Result<(), ClientError> {
    shell.registry.set_registries(&urls).await
}

/// Updates the registries offer for installed UI plugins and themes.
#[tauri::command]
async fn client_plugins_updates(
    shell: State<'_, Shell>,
    refresh: bool,
) -> Result<Vec<ClientUpdate>, ClientError> {
    shell.registry.updates(refresh).await
}

/// Applies one update.
#[tauri::command]
async fn client_plugins_update(
    shell: State<'_, Shell>,
    id: String,
    version: String,
) -> Result<Entry, ClientError> {
    shell.registry.update(&id, &version).await
}

/// The client lockfile's text.
#[tauri::command]
async fn client_lock(shell: State<'_, Shell>) -> Result<String, String> {
    let store = shell.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.lock_text())
        .await
        .map_err(|e| e.to_string())
}

/// Removes an installed UI plugin or theme.
#[tauri::command]
async fn client_plugins_remove(shell: State<'_, Shell>, id: String) -> Result<(), String> {
    let store = shell.store.clone();
    tauri::async_runtime::spawn_blocking(move || store.remove(&id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// A file the user explicitly chose in the native attachment picker.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PickedAttachment {
    name: String,
    mime_type: String,
    data: String,
    size: usize,
}

#[cfg(not(feature = "test-hooks"))]
fn mime_for_path(path: &std::path::Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("md" | "markdown") => "text/markdown",
        Some("txt" | "log") => "text/plain",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("css") => "text/css",
        Some("xml") => "application/xml",
        Some("js" | "mjs" | "cjs") => "text/javascript",
        Some(
            "ts" | "tsx" | "jsx" | "rs" | "py" | "go" | "c" | "h" | "cpp" | "java" | "sh" | "toml"
            | "yaml" | "yml" | "sql" | "svelte",
        ) => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Opens the native multi-file dialog (defaulting to `default_path` when it is an existing
/// directory) and reads only the files the user picked in that dialog (up to 16 files / 4 MiB).
#[cfg(not(feature = "test-hooks"))]
#[tauri::command]
async fn pick_attachments(
    app: tauri::AppHandle,
    title: String,
    default_path: Option<String>,
) -> Result<Vec<PickedAttachment>, CommandError> {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use tauri_plugin_dialog::DialogExt as _;

    const MAX_FILES: usize = 16;
    const MAX_BYTES: usize = 4 * 1024 * 1024;

    let mut dialog = app.dialog().file().set_title(&title);
    if let Some(dir) = default_path.as_deref().map(std::path::Path::new)
        && dir.is_dir()
    {
        dialog = dialog.set_directory(dir);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    dialog.pick_files(move |paths| {
        let _ = tx.send(paths);
    });
    let Some(picked) = rx.await.ok().flatten() else {
        return Ok(Vec::new());
    };
    let paths: Vec<PathBuf> = picked
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .collect();
    tauri::async_runtime::spawn_blocking(move || {
        if paths.len() > MAX_FILES {
            return Err(CommandError {
                code: "invalid",
                message: format!("At most {MAX_FILES} attachments per message."),
            });
        }
        let mut total = 0usize;
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let bytes = std::fs::read(&path).map_err(|e| CommandError {
                code: "io",
                message: format!("Cannot read {}: {e}", path.display()),
            })?;
            total = total.saturating_add(bytes.len());
            if total > MAX_BYTES {
                return Err(CommandError {
                    code: "invalid",
                    message: "Attachments cannot exceed 4 MB per message.".to_owned(),
                });
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "attachment".to_owned());
            out.push(PickedAttachment {
                name,
                mime_type: mime_for_path(&path).to_owned(),
                size: bytes.len(),
                data: BASE64.encode(&bytes),
            });
        }
        Ok(out)
    })
    .await
    .map_err(|e| CommandError {
        code: "internal",
        message: e.to_string(),
    })?
}

#[cfg(feature = "test-hooks")]
#[tauri::command]
async fn pick_attachments(
    _title: String,
    _default_path: Option<String>,
) -> Result<Vec<PickedAttachment>, CommandError> {
    Ok(Vec::new())
}

// Test builds keep the real plugin as a dependency: its permission set (`dialog:allow-open`)
// is what the capability grants, and the stand-in answers under the same name.
#[cfg(feature = "test-hooks")]
use tauri_plugin_dialog as _;
// Test builds report links instead of opening them (`open_external`).
#[cfg(feature = "test-hooks")]
use tauri_plugin_opener as _;

/// The `dialog` plugin of test builds: `open` returns the next queued path.
#[cfg(feature = "test-hooks")]
fn test_dialog() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    #[tauri::command]
    fn open() -> Option<String> {
        let queue = env("KUMIKIT_TEST_PICKS")?;
        kumikit_shell::test_hooks::next_pick(std::path::Path::new(&queue))
    }
    tauri::plugin::Builder::new("dialog")
        .invoke_handler(tauri::generate_handler![open])
        .build()
}

/// Opens a plugin's link in the system browser (`ctx.ui.openExternal`, ADR 0039). The UI
/// kernel asked the user; this checks the link again. Test builds report it on stdout
/// instead of starting a browser.
#[tauri::command]
async fn open_external(url: String) -> Result<(), CommandError> {
    let url = kumikit_shell::external::check(&url).map_err(|e| CommandError {
        code: "invalid",
        message: e.to_string(),
    })?;
    #[cfg(feature = "test-hooks")]
    {
        #[allow(clippy::print_stdout)]
        {
            println!("report open_external {url}");
        }
        Ok(())
    }
    #[cfg(not(feature = "test-hooks"))]
    {
        // The opener starts the platform's handler (xdg-open, open, ShellExecute) and may
        // wait on it: keep it off the async workers.
        tokio::task::spawn_blocking(move || tauri_plugin_opener::open_url(url, None::<&str>))
            .await
            .map_err(|e| CommandError {
                code: "internal",
                message: e.to_string(),
            })?
            .map_err(|e| CommandError {
                code: "internal",
                message: e.to_string(),
            })
    }
}

/// Test hook: the page reports a line on the shell's stdout.
#[cfg(feature = "test-hooks")]
#[tauri::command]
fn test_report(text: String) {
    #[allow(clippy::print_stdout)]
    {
        println!("report {text}");
    }
}

/// Keepalive of remote connections; test builds take `KUMIKIT_TEST_KEEPALIVE=<ping ms>,<idle ms>`
/// so a lost network is noticed in seconds.
fn keepalive() -> Keepalive {
    #[cfg(feature = "test-hooks")]
    if let Some((Ok(ping), Ok(idle))) = env("KUMIKIT_TEST_KEEPALIVE")
        .as_deref()
        .and_then(|v| v.split_once(','))
        .map(|(p, i)| (p.parse(), i.parse()))
    {
        return Keepalive {
            ping: std::time::Duration::from_millis(ping),
            idle: std::time::Duration::from_millis(idle),
        };
    }
    Keepalive::default()
}

/// Whether msedgedriver set up WebView2 for this process: it names the storage folder
/// (which then applies to every webview here) and passes its own browser arguments.
fn driven_webview2() -> bool {
    env("WEBVIEW2_USER_DATA_FOLDER").is_some()
        || env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
            .is_some_and(|a| a.contains("--user-data-dir") || a.contains("--remote-debugging"))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// A resource directory, or the environment variable that overrides it (06-client).
fn resource(app: &tauri::App, var: &str, name: &str) -> Option<PathBuf> {
    env(var)
        .map(PathBuf::from)
        .or_else(|| app.path().resource_dir().ok().map(|d| d.join(name)))
}

fn main() {
    let form = SchemeForm::current();
    let safe = std::env::args().any(|a| a == "--safe");
    // The open dialog only: packages and workspace folders (ADR 0013). Test builds answer
    // it from a queue file instead, since WebDriver cannot drive native dialogs.
    #[cfg(not(feature = "test-hooks"))]
    let builder = tauri::Builder::default().plugin(tauri_plugin_dialog::init());
    #[cfg(feature = "test-hooks")]
    let builder = tauri::Builder::default().plugin(test_dialog());
    #[cfg(feature = "test-hooks")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        bridge_connect,
        bridge_send,
        bridge_close,
        client_plugins_list,
        client_plugins_install,
        client_plugins_install_registry,
        client_plugins_remove,
        client_plugins_updates,
        client_plugins_update,
        client_registry_search,
        client_registries_get,
        client_registries_set,
        client_lock,
        profiles_list,
        profile_probe,
        profile_pair,
        profile_add_ssh,
        profile_update_ssh,
        profile_add_wsl,
        profile_update_wsl,
        profile_remove,
        ssh_probe,
        ssh_sync,
        wsl_distros,
        wsl_probe,
        wsl_sync,
        app_update_info,
        app_update_check,
        app_update_download,
        app_update_apply,
        window_chrome,
        pick_attachments,
        open_external,
        proxy_listen,
        proxy_close,
        webview_create,
        webview_set_bounds,
        webview_navigate,
        webview_action,
        webview_inspect,
        webview_click,
        webview_type,
        webview_pick,
        webview_pick_cancel,
        webview_snapshot,
        test_report
    ]);
    #[cfg(not(feature = "test-hooks"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        bridge_connect,
        bridge_send,
        bridge_close,
        client_plugins_list,
        client_plugins_install,
        client_plugins_install_registry,
        client_plugins_remove,
        client_plugins_updates,
        client_plugins_update,
        client_registry_search,
        client_registries_get,
        client_registries_set,
        client_lock,
        profiles_list,
        profile_probe,
        profile_pair,
        profile_add_ssh,
        profile_update_ssh,
        profile_add_wsl,
        profile_update_wsl,
        profile_remove,
        ssh_probe,
        ssh_sync,
        wsl_distros,
        wsl_probe,
        wsl_sync,
        app_update_info,
        app_update_check,
        app_update_download,
        app_update_apply,
        window_chrome,
        open_external,
        proxy_listen,
        proxy_close,
        webview_create,
        webview_set_bounds,
        webview_navigate,
        webview_action,
        webview_inspect,
        webview_click,
        webview_type,
        webview_pick,
        webview_pick_cancel,
        webview_snapshot,
        pick_attachments
    ]);
    let result = builder
        .register_uri_scheme_protocol(APP_SCHEME, move |ctx, request: Request<Vec<u8>>| {
            let shell = ctx.app_handle().state::<Shell>();
            respond(
                assets::load(&shell.ui, request.uri().path()),
                form,
                Served::App,
                None,
            )
        })
        .register_uri_scheme_protocol(PLUGIN_SCHEME, move |ctx, request: Request<Vec<u8>>| {
            let shell = ctx.app_handle().state::<Shell>();
            let origin = request
                .headers()
                .get("origin")
                .and_then(|v| v.to_str().ok());
            let uri = request.uri();
            let host = uri.host().unwrap_or("");
            let Some((id, path)) = assets::plugin_target(form, host, uri.path()) else {
                return respond(
                    assets::load(&PathBuf::new(), "/missing"),
                    form,
                    Served::Plugin,
                    origin,
                );
            };
            let asset = match shell.store.dir(&id) {
                Some(dir) => assets::load(&dir, &path),
                None => assets::load(&PathBuf::new(), "/missing"),
            };
            let served = match shell.store.panel_network(&id) {
                Some(network) => {
                    Served::Panel(assets::panel_csp(&assets::panel_source(form, &id), &network))
                }
                None => Served::Plugin,
            };
            respond(asset, form, served, origin)
        })
        .setup(move |app| {
            let exe_dir = std::env::current_exe()?
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default();
            let core_plugins = resource(app, "KUMIKIT_BUNDLED_CORE_PLUGINS", "core-plugins")
                .filter(|d| d.is_dir());
            let local = LocalCore::from_env(&env, local::current_uid(), &exe_dir, core_plugins);
            let client = local::client_data_dir(Platform::current(), &env)
                .ok_or("cannot find a client data directory; set KUMIKIT_CLIENT_DATA_DIR")?;
            let store = Store {
                bundled: resource(app, "KUMIKIT_BUNDLED_UI_PLUGINS", "ui-plugins"),
                installed: client.join("ui-plugins"),
            };
            let registry = ClientRegistry::new(&client, store.clone(), &env);
            let ui = resource(app, "KUMIKIT_UI_DIR", "ui").unwrap_or_default();
            let connections = Connections {
                profiles: Profiles::new(&client),
                secrets: TokenStore::for_platform(
                    &client,
                    env("KUMIKIT_CLIENT_SECRETS").as_deref() == Some("file"),
                ),
                ssh: kumikit_shell::ssh::program(env),
                wsl: kumikit_shell::wsl::program(env),
                keepalive: keepalive(),
                device_name: local::host_name(),
            };
            let updater = AppUpdater::from_env(&client, &env, false);
            let chrome = WindowChrome::current(&env);
            app.manage(Shell {
                bridge: Bridge::default(),
                local,
                local_gate: LocalConnectGate::default(),
                store,
                registry,
                connections,
                updater,
                chrome,
                client_dir: client.clone(),
                ui,
                webviews: Webviews::default(),
                automation: Automation::default(),
                proxies: LocalProxies::default(),
                conn_profiles: Default::default(),
            });
            let query = if safe { "?safe" } else { "" };
            let mut window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::CustomProtocol(
                    format!("{}/index.html{query}", form.origin(APP_SCHEME)).parse()?,
                ),
            )
            .title("Kumikit")
            .inner_size(1100.0, 760.0)
            // A reloaded app page has lost its plugins' webviews' handles: close them.
            .on_page_load(|webview, payload| {
                if payload.event() == PageLoadEvent::Started {
                    let app = webview.app_handle();
                    let shell = app.state::<Shell>();
                    for label in shell.webviews.drain() {
                        shell.automation.forget(&label);
                        if let Some(w) = app.get_webview(&label) {
                            let _ = w.close();
                        }
                    }
                }
            });
            #[cfg(target_os = "macos")]
            {
                window = window
                    .title_bar_style(tauri::TitleBarStyle::Overlay)
                    .hidden_title(true);
            }
            #[cfg(not(target_os = "macos"))]
            {
                window = window.decorations(false);
            }
            // The webview's storage lives in the client data directory, unless WebView2 was
            // told where to keep it: msedgedriver does that (through these variables) and
            // then waits for a file in that folder.
            let driven = driven_webview2();
            #[cfg(feature = "test-hooks")]
            {
                #[allow(clippy::print_stderr)]
                {
                    eprintln!(
                        "kumikit test-hooks: WEBVIEW2_USER_DATA_FOLDER={:?} WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS={:?}",
                        env("WEBVIEW2_USER_DATA_FOLDER"),
                        env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
                    );
                }
            }
            // Wry sets its own WebView2 arguments, which replace the ones in the
            // environment; pass the driver's on (they include its debugging port).
            if let Some(args) = env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
                window = window.additional_browser_args(&args);
            }
            if !driven {
                window = window.data_directory(client.join("webview"));
            }
            let window = window.build()?;
            // Plugins' pages go into an overlay over the app's webview (ADR 0042).
            #[cfg(target_os = "linux")]
            gtk_layer::install(&window.default_vbox()?);
            #[cfg(not(target_os = "linux"))]
            let _ = window;
            Ok(())
        })
        .build(tauri::generate_context!());
    match result {
        Ok(app) => {
            app.run(|app, event| {
                if let tauri::RunEvent::Exit = event {
                    let shell = app.state::<Shell>();
                    shell.bridge.close_all();
                }
            });
        }
        Err(e) => {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("kumikit: {e}");
            }
            std::process::exit(1);
        }
    }
}
