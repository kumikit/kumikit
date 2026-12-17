//! `kumikit:host/files@0.3.0`: workspace file access and debounced watching
//! (`docs/spec/04-plugin-host.md#files`, ADR 0040).
//!
//! Every operation checks `permissions.files` (`read-workspace` for reads and watches,
//! `workspace` for writes) and acts only inside the call's acting workspace. Absolute
//! paths, `..` components and symlinks that resolve outside the workspace root are
//! refused. All filesystem I/O runs on `spawn_blocking`.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use kumikit_kernel::Kernel;
use kumikit_kernel::grants::FilesGrant;
use kumikit_protocol::PluginTopicEvent;
use kumikit_protocol::model::WorkspaceId;
use serde_json::json;
use tokio::sync::{Notify, mpsc};
use wasmtime::component::Resource;
use wasmtime_wasi::p2::DynPollable;

use super::bindings::base::kumikit::host::types::{Error, ErrorCode};
use super::bindings::host_v3::kumikit::host0_3_0::files::{
    self, Entry, EntryKind, ListOptions, ReadResult, WatchEvent, WatchKind,
};
use super::host::{HostState, err};
use crate::manifest::Scope;

/// Largest single `read` result (4 MiB).
pub const MAX_READ_BYTES: usize = 4 * 1024 * 1024;
/// Largest single `write` payload (16 MiB).
pub const MAX_WRITE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum buffered watch events before older ones are dropped.
const WATCH_BUFFER: usize = 1024;
/// Coalescing window for debounced watch events.
const DEBOUNCE: Duration = Duration::from_millis(50);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub(super) fn io_err(e: std::io::Error) -> Error {
    let code = match e.kind() {
        std::io::ErrorKind::NotFound => ErrorCode::NotFound,
        std::io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
        std::io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
        std::io::ErrorKind::InvalidInput => ErrorCode::InvalidArgument,
        _ => ErrorCode::Io,
    };
    err(code, e.to_string())
}

/// Validates and normalizes a workspace-relative path. Refuses NUL bytes, absolute paths,
/// Windows prefixes and `..` components. `""` and `"."` normalize to an empty `PathBuf`.
pub(super) fn parse_rel(path: &str) -> Result<PathBuf, Error> {
    if path.contains('\0') {
        return Err(err(
            ErrorCode::InvalidArgument,
            "path must not contain NUL bytes",
        ));
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(err(
            ErrorCode::PermissionDenied,
            "absolute paths are not allowed",
        ));
    }
    // Reject backslashes before `Path::components()` so Windows rejects `a\b` just like
    // Unix rejects embedded backslashes (`..\secret`) — all workspace paths use `/`.
    if path.contains('\\') {
        return Err(err(
            ErrorCode::InvalidArgument,
            "use `/` as the path separator",
        ));
    }
    // Reject Windows drive prefixes (e.g. `C:foo`) even when tested on Unix.
    if path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_alphabetic() {
        return Err(err(
            ErrorCode::PermissionDenied,
            "drive-prefixed paths are not allowed",
        ));
    }
    let mut out = PathBuf::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(seg) => {
                out.push(seg);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(err(
                    ErrorCode::PermissionDenied,
                    "`..` is not allowed in workspace paths",
                ));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(err(
                    ErrorCode::PermissionDenied,
                    "absolute paths are not allowed",
                ));
            }
        }
    }
    Ok(out)
}

pub(super) fn canonical_workspace(root: &Path) -> Result<PathBuf, Error> {
    fs::canonicalize(root).map_err(io_err)
}

/// Resolves an existing path inside `canonical_root`, verifying that neither any
/// intermediate symlink nor the final target escapes `canonical_root`.
pub(super) fn resolve_existing(canonical_root: &Path, rel: &Path) -> Result<PathBuf, Error> {
    let mut cur = canonical_root.to_path_buf();
    for seg in rel.components() {
        cur.push(seg);
        let meta = fs::symlink_metadata(&cur).map_err(io_err)?;
        if meta.file_type().is_symlink() {
            let target = fs::canonicalize(&cur).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    err(
                        ErrorCode::PermissionDenied,
                        "symlink target cannot be resolved inside the workspace",
                    )
                } else {
                    io_err(e)
                }
            })?;
            if !target.starts_with(canonical_root) {
                return Err(err(
                    ErrorCode::PermissionDenied,
                    "symlink resolves outside the workspace",
                ));
            }
        }
    }
    let canon = fs::canonicalize(&cur).map_err(io_err)?;
    if !canon.starts_with(canonical_root) {
        return Err(err(
            ErrorCode::PermissionDenied,
            "path resolves outside the workspace",
        ));
    }
    Ok(canon)
}

/// Resolves a destination path for `write`, `create-dir` or `rename`: every existing
/// prefix and (if the target already exists) the target itself must resolve inside
/// `canonical_root`. Returns the path to operate on.
fn resolve_for_write(canonical_root: &Path, rel: &Path) -> Result<PathBuf, Error> {
    if rel.as_os_str().is_empty() {
        return Err(err(
            ErrorCode::InvalidArgument,
            "path must not be the workspace root",
        ));
    }
    let mut cur = canonical_root.to_path_buf();
    for seg in rel.components() {
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let target = fs::canonicalize(&cur).map_err(|_| {
                        err(
                            ErrorCode::PermissionDenied,
                            "symlink target cannot be resolved inside the workspace",
                        )
                    })?;
                    if !target.starts_with(canonical_root) {
                        return Err(err(
                            ErrorCode::PermissionDenied,
                            "symlink resolves outside the workspace",
                        ));
                    }
                } else {
                    let canon = fs::canonicalize(&cur).map_err(io_err)?;
                    if !canon.starts_with(canonical_root) {
                        return Err(err(
                            ErrorCode::PermissionDenied,
                            "path resolves outside the workspace",
                        ));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    Ok(cur)
}

pub(super) fn rel_slash(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn format_modified(meta: &Metadata) -> Option<String> {
    let sys: SystemTime = meta.modified().ok()?;
    let ts = jiff::Timestamp::try_from(sys).ok()?;
    Some(ts.to_string())
}

fn entry_from_meta(rel: &Path, meta: &Metadata, ignored: bool) -> Entry {
    let ft = meta.file_type();
    let kind = if ft.is_symlink() {
        EntryKind::Symlink
    } else if ft.is_dir() {
        EntryKind::Dir
    } else if ft.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Entry {
        path: rel_slash(rel),
        name,
        kind,
        size: if kind == EntryKind::File {
            meta.len()
        } else {
            0
        },
        modified: format_modified(meta),
        ignored,
    }
}

/// Loads `.gitignore` matchers from `canonical_root` down to `dir` (and
/// `.git/info/exclude` if present at the root), ordered deepest-first so inner rules win.
fn load_gitignores(canonical_root: &Path, dir: &Path) -> Vec<Gitignore> {
    let mut dirs = Vec::new();
    let mut cur = dir;
    loop {
        dirs.push(cur.to_path_buf());
        if cur == canonical_root {
            break;
        }
        match cur.parent() {
            Some(p) => cur = p,
            None => break,
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        let mut builder = GitignoreBuilder::new(&d);
        let mut any = false;
        let gi = d.join(".gitignore");
        if gi.is_file() {
            let _ = builder.add(&gi);
            any = true;
        }
        if d == canonical_root {
            let exclude = canonical_root.join(".git/info/exclude");
            if exclude.is_file() {
                let _ = builder.add(&exclude);
                any = true;
            }
        }
        if any && let Ok(m) = builder.build() {
            out.push(m);
        }
    }
    out
}

fn is_gitignored(matchers: &[Gitignore], full_path: &Path, is_dir: bool) -> bool {
    for m in matchers {
        match m.matched_path_or_any_parents(full_path, is_dir) {
            ignore::Match::Ignore(_) => return true,
            ignore::Match::Whitelist(_) => return false,
            ignore::Match::None => {}
        }
    }
    false
}

// ---- watch resource ----

#[derive(Debug, Clone)]
struct ForwardTarget {
    plugin: String,
    /// Legacy `plugin_topics` topic name (when forwarding to `plugin:<self>/<name>`).
    topic: Option<String>,
    /// Full bus topic string (`plugin:<self>/<name>` or `contract:<id>/<name>`).
    bus_topic: String,
    workspace: Option<WorkspaceId>,
}

#[derive(Debug)]
struct WatchState {
    buffer: VecDeque<WatchEvent>,
    ended: bool,
    forward: Option<ForwardTarget>,
}

/// The `watcher` resource held in `HostState::table`. Dropping it stops the underlying OS
/// watcher and decrements the instance's `owned_resources` counter so idle eviction can
/// resume.
pub struct WatchRes {
    state: Arc<Mutex<WatchState>>,
    notify: Arc<Notify>,
    stop: Arc<AtomicBool>,
    #[cfg(windows)]
    cancel_handle: Option<Arc<win_watch::CancelSignal>>,
    debouncer: tokio::task::JoinHandle<()>,
    watcher_task: tokio::task::JoinHandle<()>,
    workspace_id: Option<WorkspaceId>,
    owned_resources: Arc<AtomicUsize>,
}

impl std::fmt::Debug for WatchRes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchRes")
            .field("workspace_id", &self.workspace_id)
            .finish_non_exhaustive()
    }
}

impl Drop for WatchRes {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(windows)]
        if let Some(sig) = &self.cancel_handle {
            sig.signal();
        }
        self.debouncer.abort();
        self.watcher_task.abort();
        self.owned_resources.fetch_sub(1, Ordering::AcqRel);
    }
}

#[async_trait::async_trait]
impl wasmtime_wasi::p2::Pollable for WatchRes {
    async fn ready(&mut self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let s = lock(&self.state);
                if !s.buffer.is_empty() || s.ended {
                    return;
                }
            }
            notified.await;
        }
    }
}

fn watch_kind_str(k: WatchKind) -> &'static str {
    match k {
        WatchKind::Created => "created",
        WatchKind::Modified => "modified",
        WatchKind::Removed => "removed",
        WatchKind::Renamed => "renamed",
        WatchKind::Other => "other",
    }
}

fn merge_kind(prev: WatchKind, next: WatchKind) -> WatchKind {
    match (prev, next) {
        (WatchKind::Created, WatchKind::Modified) => WatchKind::Created,
        (_, k) => k,
    }
}

fn spawn_debouncer(
    mut raw_rx: mpsc::UnboundedReceiver<(String, WatchKind)>,
    state: Arc<Mutex<WatchState>>,
    notify: Arc<Notify>,
    kernel: Kernel,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut pending: BTreeMap<String, WatchKind> = BTreeMap::new();
        loop {
            if pending.is_empty() {
                match raw_rx.recv().await {
                    Some((p, k)) => {
                        pending.insert(p, k);
                    }
                    None => {
                        lock(&state).ended = true;
                        notify.notify_waiters();
                        return;
                    }
                }
            }
            let deadline = tokio::time::Instant::now() + DEBOUNCE;
            loop {
                match tokio::time::timeout_at(deadline, raw_rx.recv()).await {
                    Ok(Some((p, k))) => {
                        pending
                            .entry(p)
                            .and_modify(|e| *e = merge_kind(*e, k))
                            .or_insert(k);
                    }
                    Ok(None) => {
                        flush_batch(&mut pending, &state, &notify, &kernel);
                        lock(&state).ended = true;
                        notify.notify_waiters();
                        return;
                    }
                    Err(_) => {
                        flush_batch(&mut pending, &state, &notify, &kernel);
                        break;
                    }
                }
            }
        }
    })
}

fn flush_batch(
    pending: &mut BTreeMap<String, WatchKind>,
    state: &Arc<Mutex<WatchState>>,
    notify: &Arc<Notify>,
    kernel: &Kernel,
) {
    if pending.is_empty() {
        return;
    }
    let batch: Vec<WatchEvent> = std::mem::take(pending)
        .into_iter()
        .map(|(path, kind)| WatchEvent { path, kind })
        .collect();
    let forward = {
        let mut s = lock(state);
        for e in &batch {
            s.buffer.push_back(e.clone());
        }
        if s.buffer.len() > WATCH_BUFFER {
            let excess = s.buffer.len() - WATCH_BUFFER;
            s.buffer.drain(..excess);
        }
        s.forward.clone()
    };
    notify.notify_waiters();
    if let Some(target) = forward {
        let events: Vec<_> = batch
            .into_iter()
            .map(|e| json!({ "path": e.path, "kind": watch_kind_str(e.kind) }))
            .collect();
        let data = json!({ "events": events });
        kernel.bus_publish_live(
            target.bus_topic,
            target.workspace.clone(),
            target.plugin.clone(),
            "files.changed".to_owned(),
            data.to_string(),
        );
        if let Some(legacy_topic) = target.topic {
            let plugin = target.plugin.clone();
            kernel.publish_plugin_topic(
                target.plugin,
                legacy_topic,
                target.workspace,
                PluginTopicEvent::Event(kumikit_protocol::event::PluginEvent {
                    plugin,
                    kind: "files.changed".to_owned(),
                    data,
                }),
            );
        }
    }
}

// ---- OS-specific watcher backends ----

#[cfg(target_os = "linux")]
mod linux_watch {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures_util::StreamExt;
    use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};
    use tokio::sync::mpsc;

    use super::{Error, WatchKind, io_err, rel_slash};

    const MAX_WATCH_DIRS: usize = 4096;

    fn watch_mask() -> WatchMask {
        WatchMask::CREATE
            | WatchMask::MODIFY
            | WatchMask::DELETE
            | WatchMask::MOVED_FROM
            | WatchMask::MOVED_TO
            | WatchMask::CLOSE_WRITE
            | WatchMask::DELETE_SELF
            | WatchMask::MOVE_SELF
    }

    fn add_tree(
        watches: &mut inotify::Watches,
        map: &mut HashMap<WatchDescriptor, PathBuf>,
        canonical_root: &Path,
        dir: &Path,
        recursive: bool,
    ) {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            if map.len() >= MAX_WATCH_DIRS {
                break;
            }
            if let Ok(wd) = watches.add(&cur, watch_mask()) {
                map.insert(wd, cur.clone());
            }
            if !recursive {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&cur) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_dir()
                    && !ft.is_symlink()
                    && let Ok(canon) = std::fs::canonicalize(&p)
                    && canon.starts_with(canonical_root)
                {
                    stack.push(canon);
                }
            }
        }
    }

    pub fn start(
        canonical_root: PathBuf,
        target: PathBuf,
        recursive: bool,
        stop: Arc<AtomicBool>,
        tx: mpsc::UnboundedSender<(String, WatchKind)>,
    ) -> Result<tokio::task::JoinHandle<()>, Error> {
        let inotify = Inotify::init().map_err(io_err)?;
        let mut watches = inotify.watches();
        let mut map = HashMap::new();
        add_tree(&mut watches, &mut map, &canonical_root, &target, recursive);
        let mut stream = inotify.into_event_stream(vec![0u8; 8192]).map_err(io_err)?;
        Ok(tokio::spawn(async move {
            while let Some(item) = stream.next().await {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(ev) = item else {
                    break;
                };
                if ev.mask.contains(EventMask::IGNORED) {
                    map.remove(&ev.wd);
                    continue;
                }
                let Some(dir) = map.get(&ev.wd).cloned() else {
                    continue;
                };
                let full = match ev.name {
                    Some(name) => dir.join(name),
                    None => dir.clone(),
                };
                if recursive
                    && ev.mask.contains(EventMask::ISDIR)
                    && (ev.mask.contains(EventMask::CREATE)
                        || ev.mask.contains(EventMask::MOVED_TO))
                    && let Ok(canon) = std::fs::canonicalize(&full)
                    && canon.starts_with(&canonical_root)
                {
                    add_tree(
                        &mut stream.watches(),
                        &mut map,
                        &canonical_root,
                        &canon,
                        true,
                    );
                }
                let Ok(rel) = full.strip_prefix(&canonical_root) else {
                    continue;
                };
                let kind = if ev.mask.contains(EventMask::CREATE) {
                    WatchKind::Created
                } else if ev.mask.contains(EventMask::DELETE)
                    || ev.mask.contains(EventMask::DELETE_SELF)
                {
                    WatchKind::Removed
                } else if ev.mask.contains(EventMask::MOVED_FROM)
                    || ev.mask.contains(EventMask::MOVED_TO)
                    || ev.mask.contains(EventMask::MOVE_SELF)
                {
                    WatchKind::Renamed
                } else if ev.mask.contains(EventMask::MODIFY)
                    || ev.mask.contains(EventMask::CLOSE_WRITE)
                {
                    WatchKind::Modified
                } else {
                    WatchKind::Other
                };
                if tx.send((rel_slash(rel), kind)).is_err() {
                    break;
                }
            }
        }))
    }
}

#[cfg(target_os = "macos")]
mod macos_watch {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, SystemTime};

    use kqueue::{EventFilter, FilterFlag, Watcher};
    use tokio::sync::mpsc;

    use super::{Error, WatchKind, io_err, rel_slash};

    const MAX_NODES: usize = 1024;

    #[derive(Clone, PartialEq, Eq)]
    struct Snap {
        is_dir: bool,
        len: u64,
        modified: Option<SystemTime>,
    }

    fn scan(canonical_root: &Path, target: &Path, recursive: bool) -> HashMap<PathBuf, Snap> {
        let mut out = HashMap::new();
        let mut stack = vec![target.to_path_buf()];
        while let Some(dir) = stack.pop() {
            if out.len() >= MAX_NODES {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                let Ok(meta) = std::fs::symlink_metadata(&p) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                let is_dir = meta.is_dir();
                out.insert(
                    p.clone(),
                    Snap {
                        is_dir,
                        len: if is_dir { 0 } else { meta.len() },
                        modified: meta.modified().ok(),
                    },
                );
                if recursive && is_dir && p.starts_with(canonical_root) {
                    stack.push(p);
                }
            }
        }
        out
    }

    fn sync_watches(watcher: &mut Watcher, watched: &mut HashSet<PathBuf>, paths: &[PathBuf]) {
        let flags = FilterFlag::NOTE_WRITE
            | FilterFlag::NOTE_EXTEND
            | FilterFlag::NOTE_DELETE
            | FilterFlag::NOTE_RENAME
            | FilterFlag::NOTE_ATTRIB;
        for p in paths {
            if watched.len() >= MAX_NODES {
                break;
            }
            if !watched.contains(p)
                && watcher
                    .add_filename(p, EventFilter::EVFILT_VNODE, flags)
                    .is_ok()
            {
                watched.insert(p.clone());
            }
        }
        let wanted: HashSet<&PathBuf> = paths.iter().collect();
        watched.retain(|p| {
            if wanted.contains(p) {
                true
            } else {
                let _ = watcher.remove_filename(p, EventFilter::EVFILT_VNODE);
                false
            }
        });
    }

    pub fn start(
        canonical_root: PathBuf,
        target: PathBuf,
        recursive: bool,
        stop: Arc<AtomicBool>,
        tx: mpsc::UnboundedSender<(String, WatchKind)>,
    ) -> Result<tokio::task::JoinHandle<()>, Error> {
        let mut watcher = Watcher::new().map_err(io_err)?;
        let mut snap = scan(&canonical_root, &target, recursive);
        let mut watched = HashSet::new();
        let mut all: Vec<PathBuf> = snap.keys().cloned().collect();
        all.push(target.clone());
        sync_watches(&mut watcher, &mut watched, &all);
        watcher.watch().map_err(io_err)?;

        Ok(tokio::task::spawn_blocking(move || {
            while !stop.load(Ordering::Acquire) {
                let ev = watcher.poll(Some(Duration::from_millis(25)));
                if ev.is_none() {
                    continue;
                }
                let next = scan(&canonical_root, &target, recursive);
                for (p, s) in &next {
                    let Ok(rel) = p.strip_prefix(&canonical_root) else {
                        continue;
                    };
                    match snap.get(p) {
                        None => {
                            let _ = tx.send((rel_slash(rel), WatchKind::Created));
                        }
                        Some(old) if old != s => {
                            let _ = tx.send((rel_slash(rel), WatchKind::Modified));
                        }
                        _ => {}
                    }
                }
                for p in snap.keys() {
                    if !next.contains_key(p)
                        && let Ok(rel) = p.strip_prefix(&canonical_root)
                    {
                        let _ = tx.send((rel_slash(rel), WatchKind::Removed));
                    }
                }
                snap = next;
                let mut all: Vec<PathBuf> = snap.keys().cloned().collect();
                all.push(target.clone());
                sync_watches(&mut watcher, &mut watched, &all);
                let _ = watcher.watch();
            }
        }))
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win_watch {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::sync::mpsc;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_REMOVED,
        FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_CREATION,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
        FILE_NOTIFY_CHANGE_SIZE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
    };

    use super::{Error, WatchKind, io_err, rel_slash};

    /// Wraps a Windows manual-reset event HANDLE so `WatchRes::drop` wakes the blocking
    /// watcher thread immediately.
    pub struct CancelSignal {
        handle: isize,
        closed: AtomicBool,
    }

    impl CancelSignal {
        fn new() -> Result<Arc<Self>, Error> {
            let h = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if h.is_null() {
                return Err(io_err(std::io::Error::last_os_error()));
            }
            Ok(Arc::new(CancelSignal {
                handle: h as isize,
                closed: AtomicBool::new(false),
            }))
        }

        fn raw(&self) -> HANDLE {
            self.handle as HANDLE
        }

        pub fn signal(&self) {
            if !self.closed.load(Ordering::Acquire) {
                unsafe {
                    SetEvent(self.raw());
                }
            }
        }
    }

    impl Drop for CancelSignal {
        fn drop(&mut self) {
            if !self.closed.swap(true, Ordering::AcqRel) {
                unsafe {
                    CloseHandle(self.raw());
                }
            }
        }
    }

    struct RawHandle(HANDLE);
    unsafe impl Send for RawHandle {}
    impl RawHandle {
        fn raw(&self) -> HANDLE {
            self.0
        }
    }
    impl Drop for RawHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn start(
        canonical_root: PathBuf,
        target: PathBuf,
        recursive: bool,
        stop: Arc<AtomicBool>,
        tx: mpsc::UnboundedSender<(String, WatchKind)>,
    ) -> Result<(tokio::task::JoinHandle<()>, Arc<CancelSignal>), Error> {
        let wide: Vec<u16> = target
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dir = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if dir == INVALID_HANDLE_VALUE {
            return Err(io_err(std::io::Error::last_os_error()));
        }
        let dir = RawHandle(dir);
        let io_event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if io_event.is_null() {
            return Err(io_err(std::io::Error::last_os_error()));
        }
        let io_event = RawHandle(io_event);
        let cancel = CancelSignal::new()?;
        let cancel_worker = Arc::clone(&cancel);

        let task = tokio::task::spawn_blocking(move || {
            let mut buf = vec![0u32; 4096];
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_SIZE
                | FILE_NOTIFY_CHANGE_CREATION;
            while !stop.load(Ordering::Acquire) {
                unsafe {
                    ResetEvent(io_event.raw());
                }
                let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
                ov.hEvent = io_event.raw();
                let ok = unsafe {
                    ReadDirectoryChangesW(
                        dir.raw(),
                        buf.as_mut_ptr().cast(),
                        (buf.len() * std::mem::size_of::<u32>()) as u32,
                        i32::from(recursive),
                        filter,
                        ptr::null_mut(),
                        &mut ov,
                        None,
                    )
                };
                if ok == 0 {
                    break;
                }
                let handles = [io_event.raw(), cancel_worker.raw()];
                let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if wait != WAIT_OBJECT_0 || stop.load(Ordering::Acquire) {
                    let mut cancelled_bytes = 0u32;
                    unsafe {
                        CancelIoEx(dir.raw(), &ov);
                        let _ = GetOverlappedResult(dir.raw(), &ov, &mut cancelled_bytes, 1);
                    }
                    break;
                }
                let mut bytes = 0u32;
                let got = unsafe { GetOverlappedResult(dir.raw(), &ov, &mut bytes, 0) };
                if got == 0 {
                    let _ = unsafe { GetLastError() };
                    break;
                }
                if bytes == 0 {
                    continue;
                }
                let raw = buf.as_ptr().cast::<u8>();
                let mut offset = 0usize;
                while offset < bytes as usize {
                    let info = unsafe { &*(raw.add(offset).cast::<FILE_NOTIFY_INFORMATION>()) };
                    let name_len = (info.FileNameLength as usize) / 2;
                    let slice =
                        unsafe { std::slice::from_raw_parts(info.FileName.as_ptr(), name_len) };
                    let rel_from_target = PathBuf::from(OsString::from_wide(slice));
                    let full = target.join(rel_from_target);
                    if let Ok(rel) = full.strip_prefix(&canonical_root) {
                        let kind = match info.Action {
                            FILE_ACTION_ADDED => WatchKind::Created,
                            FILE_ACTION_REMOVED => WatchKind::Removed,
                            FILE_ACTION_MODIFIED => WatchKind::Modified,
                            FILE_ACTION_RENAMED_OLD_NAME | FILE_ACTION_RENAMED_NEW_NAME => {
                                WatchKind::Renamed
                            }
                            _ => WatchKind::Other,
                        };
                        if tx.send((rel_slash(rel), kind)).is_err() {
                            return;
                        }
                    }
                    if info.NextEntryOffset == 0 {
                        break;
                    }
                    offset += info.NextEntryOffset as usize;
                }
            }
        });
        Ok((task, cancel))
    }
}

// ---- host trait implementations ----

impl HostState {
    pub(super) fn check_files_read(&self, op: &str) -> Result<PathBuf, Error> {
        match self.id.grants.files {
            FilesGrant::ReadWorkspace | FilesGrant::Workspace => {}
            FilesGrant::None => {
                return Err(self.deny(
                    op,
                    "files access is not granted (needs permissions.files)".into(),
                ));
            }
        }
        self.id
            .workspaces
            .first()
            .cloned()
            .ok_or_else(|| self.deny(op, "this call has no acting workspace".into()))
    }

    fn check_files_write(&self, op: &str) -> Result<PathBuf, Error> {
        match self.id.grants.files {
            FilesGrant::Workspace => {}
            FilesGrant::None | FilesGrant::ReadWorkspace => {
                return Err(self.deny(
                    op,
                    "workspace write access is not granted (needs permissions.files = \"workspace\")"
                        .into(),
                ));
            }
        }
        self.id
            .workspaces
            .first()
            .cloned()
            .ok_or_else(|| self.deny(op, "this call has no acting workspace".into()))
    }
}

impl files::Host for HostState {
    async fn list(&mut self, path: String, options: ListOptions) -> Result<Vec<Entry>, Error> {
        let root = self.check_files_read("files.list")?;
        let rel = parse_rel(&path)?;
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let dir = resolve_existing(&canon_root, &rel)?;
            let meta = fs::metadata(&dir).map_err(io_err)?;
            if !meta.is_dir() {
                return Err(err(ErrorCode::InvalidArgument, "path is not a directory"));
            }
            let matchers = load_gitignores(&canon_root, &dir);
            let mut entries = Vec::new();
            for item in fs::read_dir(&dir).map_err(io_err)? {
                let item = item.map_err(io_err)?;
                let name = item.file_name().to_string_lossy().into_owned();
                if !options.include_hidden && name.starts_with('.') {
                    continue;
                }
                let full = item.path();
                let meta = match fs::symlink_metadata(&full) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let is_dir = meta.is_dir();
                let ignored = is_gitignored(&matchers, &full, is_dir);
                if options.respect_gitignore && ignored {
                    continue;
                }
                let entry_rel = if rel.as_os_str().is_empty() {
                    PathBuf::from(&name)
                } else {
                    rel.join(&name)
                };
                entries.push(entry_from_meta(&entry_rel, &meta, ignored));
            }
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(entries)
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn stat(&mut self, path: String) -> Result<Entry, Error> {
        let root = self.check_files_read("files.stat")?;
        let rel = parse_rel(&path)?;
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_existing(&canon_root, &rel)?;
            let meta = fs::metadata(&target).map_err(io_err)?;
            Ok(entry_from_meta(&rel, &meta, false))
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn read(&mut self, path: String, offset: u64, max: u32) -> Result<ReadResult, Error> {
        let root = self.check_files_read("files.read")?;
        let rel = parse_rel(&path)?;
        let cap = (max as usize).min(MAX_READ_BYTES);
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_existing(&canon_root, &rel)?;
            let meta = fs::metadata(&target).map_err(io_err)?;
            if meta.is_dir() {
                return Err(err(ErrorCode::InvalidArgument, "path is a directory"));
            }
            let total_size = meta.len();
            if offset >= total_size || cap == 0 {
                return Ok(ReadResult {
                    bytes: Vec::new(),
                    total_size,
                    eof: offset >= total_size,
                });
            }
            let mut f = File::open(&target).map_err(io_err)?;
            f.seek(SeekFrom::Start(offset)).map_err(io_err)?;
            let want = cap.min((total_size - offset) as usize);
            let mut bytes = vec![0u8; want];
            let mut filled = 0usize;
            while filled < want {
                let n = f.read(&mut bytes[filled..]).map_err(io_err)?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            bytes.truncate(filled);
            let eof = offset.saturating_add(bytes.len() as u64) >= total_size;
            Ok(ReadResult {
                bytes,
                total_size,
                eof,
            })
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn write(&mut self, path: String, bytes: Vec<u8>) -> Result<(), Error> {
        let root = self.check_files_write("files.write")?;
        if bytes.len() > MAX_WRITE_BYTES {
            return Err(err(
                ErrorCode::Limit,
                format!("write exceeds the {} MiB limit", MAX_WRITE_BYTES >> 20),
            ));
        }
        let rel = parse_rel(&path)?;
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_for_write(&canon_root, &rel)?;
            if let Some(parent) = target.parent()
                && !parent.is_dir()
            {
                return Err(err(ErrorCode::NotFound, "parent directory does not exist"));
            }
            fs::write(&target, &bytes).map_err(io_err)
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn rename(&mut self, source: String, dest: String) -> Result<(), Error> {
        let root = self.check_files_write("files.rename")?;
        let src_rel = parse_rel(&source)?;
        let dst_rel = parse_rel(&dest)?;
        if src_rel.as_os_str().is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "cannot rename the workspace root",
            ));
        }
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let src = resolve_existing(&canon_root, &src_rel)?;
            let dst = resolve_for_write(&canon_root, &dst_rel)?;
            fs::rename(&src, &dst).map_err(io_err)
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn remove(&mut self, path: String, recursive: bool) -> Result<(), Error> {
        let root = self.check_files_write("files.remove")?;
        let rel = parse_rel(&path)?;
        if rel.as_os_str().is_empty() {
            return Err(err(
                ErrorCode::InvalidArgument,
                "cannot remove the workspace root",
            ));
        }
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_existing(&canon_root, &rel)?;
            let meta = fs::symlink_metadata(&target).map_err(io_err)?;
            if meta.is_dir() {
                if recursive {
                    fs::remove_dir_all(&target).map_err(io_err)
                } else {
                    fs::remove_dir(&target).map_err(io_err)
                }
            } else {
                fs::remove_file(&target).map_err(io_err)
            }
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn create_dir(&mut self, path: String, parents: bool) -> Result<(), Error> {
        let root = self.check_files_write("files.create_dir")?;
        let rel = parse_rel(&path)?;
        tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_for_write(&canon_root, &rel)?;
            if parents {
                fs::create_dir_all(&target).map_err(io_err)
            } else {
                fs::create_dir(&target).map_err(io_err)
            }
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))?
    }

    async fn watch(&mut self, path: String, recursive: bool) -> Result<Resource<WatchRes>, Error> {
        let root = self.check_files_read("files.watch")?;
        let rel = parse_rel(&path)?;
        let (canon_root, target) = tokio::task::spawn_blocking(move || {
            let canon_root = canonical_workspace(&root)?;
            let target = resolve_existing(&canon_root, &rel)?;
            let meta = fs::metadata(&target).map_err(io_err)?;
            if !meta.is_dir() {
                return Err(err(
                    ErrorCode::InvalidArgument,
                    "watch path must be a directory",
                ));
            }
            Ok((canon_root, target))
        })
        .await
        .map_err(|e| err(ErrorCode::Internal, e.to_string()))??;

        let (raw_tx, raw_rx) = mpsc::unbounded_channel();
        let state = Arc::new(Mutex::new(WatchState {
            buffer: VecDeque::new(),
            ended: false,
            forward: None,
        }));
        let notify = Arc::new(Notify::new());
        let stop = Arc::new(AtomicBool::new(false));
        let debouncer = spawn_debouncer(
            raw_rx,
            Arc::clone(&state),
            Arc::clone(&notify),
            self.kernel.clone(),
        );

        #[cfg(target_os = "linux")]
        let watcher_task =
            linux_watch::start(canon_root, target, recursive, Arc::clone(&stop), raw_tx)
                .inspect_err(|_| debouncer.abort())?;

        #[cfg(target_os = "macos")]
        let watcher_task =
            macos_watch::start(canon_root, target, recursive, Arc::clone(&stop), raw_tx)
                .inspect_err(|_| debouncer.abort())?;

        #[cfg(windows)]
        let (watcher_task, cancel_handle) = {
            let (t, c) = win_watch::start(canon_root, target, recursive, Arc::clone(&stop), raw_tx)
                .inspect_err(|_| debouncer.abort())?;
            (t, Some(c))
        };

        let owned_resources = Arc::clone(&self.owned_resources);
        owned_resources.fetch_add(1, Ordering::AcqRel);
        let res = WatchRes {
            state,
            notify,
            stop,
            #[cfg(windows)]
            cancel_handle,
            debouncer,
            watcher_task,
            workspace_id: self.call_workspace.clone(),
            owned_resources,
        };
        self.table
            .push(res)
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))
    }
}

impl files::HostWatcher for HostState {
    async fn subscribe(
        &mut self,
        watcher: Resource<WatchRes>,
    ) -> wasmtime::Result<Resource<DynPollable>> {
        wasmtime_wasi::p2::subscribe(&mut self.table, watcher)
    }

    async fn next(
        &mut self,
        watcher: Resource<WatchRes>,
        max: u32,
    ) -> Result<Vec<WatchEvent>, Error> {
        let res = self
            .table
            .get(&watcher)
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        let mut s = lock(&res.state);
        if s.buffer.is_empty() && s.ended {
            return Err(err(ErrorCode::Conflict, "the watch has ended"));
        }
        let n = (max as usize).min(s.buffer.len());
        Ok(s.buffer.drain(..n).collect())
    }

    async fn forward(&mut self, watcher: Resource<WatchRes>, topic: String) -> Result<(), Error> {
        let scope = self.id.topics.get(&topic).copied().ok_or_else(|| {
            err(
                ErrorCode::InvalidArgument,
                format!("topic `{topic}` is not declared in this plugin's manifest"),
            )
        })?;
        let plugin = self.id.plugin.clone();
        let res = self
            .table
            .get(&watcher)
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        let workspace = match scope {
            Scope::Core => None,
            Scope::Workspace => Some(res.workspace_id.clone().ok_or_else(|| {
                err(
                    ErrorCode::InvalidArgument,
                    format!(
                        "topic `{topic}` is workspace-scoped, but this watch has no workspace id"
                    ),
                )
            })?),
        };
        let bus_topic = format!("plugin:{plugin}/{topic}");
        lock(&res.state).forward = Some(ForwardTarget {
            plugin,
            topic: Some(topic),
            bus_topic,
            workspace,
        });
        Ok(())
    }

    async fn drop(&mut self, watcher: Resource<WatchRes>) -> wasmtime::Result<()> {
        self.table.delete(watcher)?;
        Ok(())
    }
}

impl HostState {
    /// Sets a watcher's forward target to a full 0.6 bus topic (`plugin:<self>/<name>` or
    /// `contract:<id>/<name>`).
    pub(crate) fn forward_watcher_to_bus(
        &mut self,
        watcher: Resource<WatchRes>,
        bus_topic: String,
        legacy_topic: Option<String>,
        scope: Option<Scope>,
    ) -> Result<(), Error> {
        let plugin = self.id.plugin.clone();
        let res = self
            .table
            .get(&watcher)
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        let workspace = match scope {
            Some(Scope::Core) => None,
            Some(Scope::Workspace) => Some(res.workspace_id.clone().ok_or_else(|| {
                err(
                    ErrorCode::InvalidArgument,
                    format!(
                        "topic `{bus_topic}` is workspace-scoped, but this watch has no workspace id"
                    ),
                )
            })?),
            None => res.workspace_id.clone(),
        };
        lock(&res.state).forward = Some(ForwardTarget {
            plugin,
            topic: legacy_topic,
            bus_topic,
            workspace,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        for bad in [
            "/etc/passwd",
            "\\windows\\system32",
            "C:foo",
            "../secret",
            "a/../../secret",
            "..",
            "a\\b",
            "foo\0bar",
        ] {
            assert!(parse_rel(bad).is_err(), "expected error for {bad:?}");
        }
        assert_eq!(parse_rel("").unwrap(), PathBuf::new());
        assert_eq!(parse_rel(".").unwrap(), PathBuf::new());
        assert_eq!(parse_rel("./a/b").unwrap(), PathBuf::from("a/b"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escaping_workspace() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "top secret").unwrap();

        let ws = tempfile::tempdir().unwrap();
        let canon_ws = canonical_workspace(ws.path()).unwrap();
        std::os::unix::fs::symlink(&secret, ws.path().join("link.txt")).unwrap();
        std::os::unix::fs::symlink(outside.path(), ws.path().join("dirlink")).unwrap();

        let e = resolve_existing(&canon_ws, Path::new("link.txt")).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        let e = resolve_existing(&canon_ws, Path::new("dirlink/secret.txt")).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        let e = resolve_for_write(&canon_ws, Path::new("dirlink/new.txt")).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        let e = resolve_for_write(&canon_ws, Path::new("link.txt")).unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
    }
}
