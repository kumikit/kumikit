//! Kernel-owned PTY sessions (`docs/decisions/0041-kernel-owned-pty-sessions.md`,
//! `docs/spec/03-kernel.md#processes`).
//!
//! A plugin asks the host to open a PTY session; the kernel's process supervisor starts
//! the program in a pseudo terminal via `portable-pty` and holds the session until the
//! program exits, a client closes it, the owning plugin is disabled/removed, or the core
//! stops. Clients read output and write input directly over the protocol without waking
//! the plugin's WASM instance.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use kumikit_protocol::model::WorkspaceId;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{Notify, oneshot};

use crate::grants::Grants;

use super::{
    ENV_REFUSED_PREFIXES, ProcessError, Supervisor, check_env_name, env_allowed, env_name_eq,
    is_bare_name, lock, plain_path, set_env,
};

/// Default per-session scrollback ring buffer size (1 MiB, ADR 0041).
pub const PTY_SCROLLBACK_DEFAULT: usize = 1 << 20;

/// Maximum terminal width/height accepted on open or resize.
pub const PTY_MAX_COLS: u16 = 1000;
/// Maximum terminal height accepted on open or resize.
pub const PTY_MAX_ROWS: u16 = 1000;

/// Maximum bytes accepted in a single write call (256 KiB).
pub const PTY_MAX_WRITE: usize = 256 * 1024;

const PTY_READ_CHUNK: usize = 8192;

/// ConPTY's start-up cursor position request (`ESC [ 6 n`), Windows only: see
/// [`answer_startup_query`].
#[cfg_attr(not(windows), allow(dead_code))]
const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// How far into a session's first output ConPTY's start-up query is looked for.
#[cfg_attr(not(windows), allow(dead_code))]
const STARTUP_WINDOW: usize = 256;

/// Removes ConPTY's start-up cursor position request from the first output of a session
/// and returns whether it was there. ConPTY (created by `portable-pty` with
/// `PSEUDOCONSOLE_INHERIT_CURSOR`) sends it once and holds every later byte until it is
/// answered. The kernel answers it itself: a session may run with no terminal attached,
/// and a terminal that reattached would otherwise answer the replayed request again,
/// typing the reply into the shell.
#[cfg_attr(not(windows), allow(dead_code))]
fn answer_startup_query(data: &mut Vec<u8>, seen: usize) -> bool {
    if seen >= STARTUP_WINDOW {
        return false;
    }
    match data
        .windows(CURSOR_QUERY.len())
        .position(|w| w == CURSOR_QUERY)
    {
        Some(at) if seen + at < STARTUP_WINDOW => {
            data.drain(at..at + CURSOR_QUERY.len());
            true
        }
        _ => false,
    }
}

/// How long after the child exits ConPTY may still render its last output before the
/// pseudo-console is closed (Windows only). ConPTY ends its output only when closed.
#[cfg(windows)]
const CONPTY_FLUSH: std::time::Duration = std::time::Duration::from_millis(250);

/// What a plugin asks to open in a PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyOpenRequest {
    /// `"$SHELL"` (the user's login shell) or a bare program name listed in
    /// `permissions.pty`.
    pub program: String,
    /// Arguments passed to the program.
    pub args: Vec<String>,
    /// Working directory; defaults to the first acting workspace.
    pub cwd: Option<String>,
    /// Initial column count (`1..=1000`).
    pub cols: u16,
    /// Initial row count (`1..=1000`).
    pub rows: u16,
    /// Optional display title; defaults to `program`.
    pub title: Option<String>,
    /// Extra environment variables (e.g. from plugin settings). Never carries secrets.
    pub env: Vec<(String, String)>,
}

/// Everything a PTY open request is checked against.
#[derive(Debug)]
pub struct PtyContext<'a> {
    /// Owning plugin id.
    pub plugin: &'a str,
    /// Workspace the session belongs to.
    pub workspace: WorkspaceId,
    /// Plugin's granted permissions.
    pub grants: &'a Grants,
    /// Canonicalizable workspace roots the plugin acts for; the first is the default `cwd`.
    pub workspaces: &'a [PathBuf],
}

/// Public snapshot of a PTY session's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtySessionInfo {
    /// Session id (ULID).
    pub id: String,
    /// Owning plugin id.
    pub plugin: String,
    /// Workspace id the session belongs to.
    pub workspace: WorkspaceId,
    /// Requested program name (e.g. `"$SHELL"` or `"bash"`).
    pub program: String,
    /// Display title.
    pub title: String,
    /// Current columns.
    pub cols: u16,
    /// Current rows.
    pub rows: u16,
    /// Whether the child is still running.
    pub running: bool,
    /// Exit code once the child has exited, if reported by the OS.
    pub exit_code: Option<i32>,
    /// Highest sequence number emitted so far (0 before any output or exit).
    pub last_seq: u64,
}

/// One event streamed to subscribers of a PTY session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyStreamEvent {
    /// Raw bytes emitted by the PTY.
    Output {
        /// Monotonic sequence number within this session.
        seq: u64,
        /// Output bytes.
        data: Vec<u8>,
    },
    /// The child process exited.
    Exited {
        /// Monotonic sequence number within this session.
        seq: u64,
        /// Process exit code, when available.
        code: Option<i32>,
    },
}

struct ScrollbackChunk {
    seq: u64,
    data: Vec<u8>,
}

struct PtyState {
    cols: u16,
    rows: u16,
    next_seq: u64,
    scrollback: VecDeque<ScrollbackChunk>,
    scrollback_bytes: usize,
    exited: Option<(u64, Option<i32>)>,
    closed: bool,
}

/// A live or recently exited kernel-owned PTY session.
pub struct PtySession {
    id: String,
    plugin: String,
    workspace: WorkspaceId,
    program: String,
    title: String,
    scrollback_limit: usize,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    state: Mutex<PtyState>,
    changed: Notify,
}

impl std::fmt::Debug for PtySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PtySession")
            .field("id", &self.id)
            .field("plugin", &self.plugin)
            .field("workspace", &self.workspace)
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

struct CheckedPty {
    resolved: PathBuf,
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
}

fn check_size(cols: u16, rows: u16) -> Result<(), ProcessError> {
    if cols == 0 || cols > PTY_MAX_COLS || rows == 0 || rows > PTY_MAX_ROWS {
        return Err(ProcessError::InvalidArgument(format!(
            "terminal size {cols}x{rows} must be within 1..={PTY_MAX_COLS} x 1..={PTY_MAX_ROWS}"
        )));
    }
    Ok(())
}

impl Supervisor {
    /// Opens a kernel-owned PTY session after verifying `ctx.grants.pty` and workspace
    /// containment. Every refusal is logged with the plugin id.
    pub async fn open_pty(
        &self,
        ctx: &PtyContext<'_>,
        req: PtyOpenRequest,
    ) -> Result<PtySessionInfo, ProcessError> {
        self.open_pty_with_scrollback(ctx, req, PTY_SCROLLBACK_DEFAULT)
            .await
    }

    /// Opens a PTY session with an explicit scrollback cap (used by tests as well as
    /// [`Self::open_pty`]).
    pub async fn open_pty_with_scrollback(
        &self,
        ctx: &PtyContext<'_>,
        req: PtyOpenRequest,
        scrollback_limit: usize,
    ) -> Result<PtySessionInfo, ProcessError> {
        check_size(req.cols, req.rows)?;
        let program = if req.program == "$SHELL" {
            "sh"
        } else {
            req.program.as_str()
        };
        let path = self.path_for(ctx.plugin, program).await;
        let checked = self.check_pty(ctx, &req, &path).inspect_err(|e| {
            if let ProcessError::PermissionDenied(reason) = e {
                tracing::warn!(plugin = ctx.plugin, op = "pty.open", %reason, "permission denied");
            }
        })?;

        let cols = req.cols;
        let rows = req.rows;
        let args = req.args.clone();
        let program_label = req.program.clone();
        let resolved = checked.resolved.clone();
        let cwd = checked.cwd.clone();
        let env = checked.env;

        let spawned = tokio::task::spawn_blocking(move || {
            let pty_system = native_pty_system();
            let pair = pty_system
                .openpty(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| ProcessError::Io(format!("cannot allocate pty: {e}")))?;

            let mut cmd = CommandBuilder::new(&resolved);
            cmd.args(&args);
            cmd.cwd(plain_path(&cwd));
            cmd.env_clear();
            for (k, v) in env {
                cmd.env(k, v);
            }

            let child = pair
                .slave
                .spawn_command(cmd)
                .map_err(|e| ProcessError::Io(format!("cannot start {program_label}: {e}")))?;
            // Drop the slave side immediately so EOF reaches the master reader once the
            // child exits (required on Unix PTYs and Windows ConPTY alike).
            drop(pair.slave);

            let reader = pair
                .master
                .try_clone_reader()
                .map_err(|e| ProcessError::Io(format!("cannot read pty: {e}")))?;
            let writer = pair
                .master
                .take_writer()
                .map_err(|e| ProcessError::Io(format!("cannot write pty: {e}")))?;
            let killer = child.clone_killer();
            Ok::<_, ProcessError>((pair.master, reader, writer, child, killer))
        })
        .await
        .map_err(|e| ProcessError::Io(format!("pty open task failed: {e}")))??;

        let (master, mut reader, writer, mut child, killer) = spawned;
        let id = ulid::Ulid::generate().to_string();
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&req.program)
            .to_owned();

        let session = Arc::new(PtySession {
            id: id.clone(),
            plugin: ctx.plugin.to_owned(),
            workspace: ctx.workspace.clone(),
            program: req.program.clone(),
            title,
            scrollback_limit: scrollback_limit.max(1),
            master: Mutex::new(Some(master)),
            writer: Mutex::new(Some(writer)),
            killer: Mutex::new(killer),
            state: Mutex::new(PtyState {
                cols,
                rows,
                next_seq: 0,
                scrollback: VecDeque::new(),
                scrollback_bytes: 0,
                exited: None,
                closed: false,
            }),
            changed: Notify::new(),
        });

        tracing::info!(
            plugin = ctx.plugin,
            pty = %id,
            program = %req.program,
            resolved = %checked.resolved.display(),
            cols,
            rows,
            "pty session started"
        );

        let (exit_tx, exit_rx) = oneshot::channel::<Option<i32>>();
        #[cfg(windows)]
        let conpty = Arc::clone(&session);
        tokio::task::spawn_blocking(move || {
            let code = child
                .wait()
                .ok()
                .map(|s| i32::try_from(s.exit_code()).unwrap_or(1));
            let _ = exit_tx.send(code);
            // ConPTY keeps its output open after the child exits; closing the
            // pseudo-console ends it, so the reader sees EOF and the session is marked
            // exited. The flush delay lets ConPTY render the child's last output first.
            #[cfg(windows)]
            {
                std::thread::sleep(CONPTY_FLUSH);
                lock(&conpty.writer).take();
                lock(&conpty.master).take();
            }
        });

        let reader_session = Arc::clone(&session);
        tokio::task::spawn_blocking(move || {
            let mut buf = [0u8; PTY_READ_CHUNK];
            #[cfg(windows)]
            let mut seen = 0usize;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        #[allow(unused_mut)]
                        let mut data = buf[..n].to_vec();
                        #[cfg(windows)]
                        {
                            if answer_startup_query(&mut data, seen) {
                                // The cursor is at the top left of a new console.
                                if let Some(w) = lock(&reader_session.writer).as_mut() {
                                    let _ = w.write_all(b"\x1b[1;1R").and_then(|()| w.flush());
                                }
                            }
                            seen = seen.saturating_add(n);
                        }
                        if !data.is_empty() {
                            reader_session.push_output(data);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            // Wait briefly for the OS exit status so `pty.exited` carries the exit code
            // and is strictly ordered after the final `pty.output` chunk.
            let code = exit_rx.blocking_recv().ok().flatten();
            reader_session.mark_exited(code);
        });

        let info = session.info();
        lock(&self.inner.ptys).insert(id, session);
        Ok(info)
    }

    fn check_pty(
        &self,
        ctx: &PtyContext<'_>,
        req: &PtyOpenRequest,
        path: &OsString,
    ) -> Result<CheckedPty, ProcessError> {
        let program = req.program.as_str();
        let is_shell_alias = program == "$SHELL";
        if !is_shell_alias && !is_bare_name(program) {
            return Err(ProcessError::PermissionDenied(format!(
                "`{program}` is not a bare program name or `$SHELL`; only entries in permissions.pty can be opened"
            )));
        }
        if !ctx.grants.may_pty(program) {
            return Err(ProcessError::PermissionDenied(format!(
                "`{program}` is not in permissions.pty"
            )));
        }

        let roots: Vec<PathBuf> = ctx
            .workspaces
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect();
        let Some(first) = roots.first() else {
            return Err(ProcessError::PermissionDenied(
                "a PTY can only be opened for a workspace".into(),
            ));
        };
        let cwd = match &req.cwd {
            None => first.clone(),
            Some(c) => {
                let p = Path::new(c);
                let joined = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    first.join(p)
                };
                let canon = std::fs::canonicalize(&joined).map_err(|e| {
                    ProcessError::InvalidArgument(format!("working directory {c}: {e}"))
                })?;
                if !roots.iter().any(|r| canon.starts_with(r)) {
                    return Err(ProcessError::PermissionDenied(format!(
                        "working directory {c} is outside the workspace"
                    )));
                }
                canon
            }
        };

        let mut env: Vec<(OsString, OsString)> = self
            .inner
            .config
            .env
            .iter()
            .filter(|(k, _)| {
                let name = k.to_string_lossy();
                env_allowed(&name) || env_name_eq(&name, "COLORTERM")
            })
            .cloned()
            .collect();
        let needs_term = !env.iter().any(|(k, v)| {
            env_name_eq(&k.to_string_lossy(), "TERM") && {
                let s = v.to_string_lossy();
                let trimmed = s.trim();
                !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("dumb")
            }
        });
        if needs_term {
            set_env(&mut env, "TERM", OsString::from("xterm-256color"));
        }
        let needs_colorterm = !env.iter().any(|(k, v)| {
            env_name_eq(&k.to_string_lossy(), "COLORTERM") && !v.to_string_lossy().trim().is_empty()
        });
        if needs_colorterm {
            set_env(&mut env, "COLORTERM", OsString::from("truecolor"));
        }
        for (k, v) in &req.env {
            check_env_name(k)?;
            if ENV_REFUSED_PREFIXES
                .iter()
                .any(|p| k.to_ascii_uppercase().starts_with(p))
            {
                return Err(ProcessError::PermissionDenied(format!(
                    "plugins may not set {k}"
                )));
            }
            set_env(&mut env, k, v.into());
        }

        if !path.is_empty() {
            set_env(&mut env, "PATH", path.clone());
        }
        let resolved = if is_shell_alias {
            self.resolve_login_shell(path, &cwd)?
        } else {
            which::which_in(program, Some(path), &cwd)
                .map_err(|_| ProcessError::NotFound(format!("`{program}` was not found on PATH")))?
        };
        Ok(CheckedPty { resolved, cwd, env })
    }

    fn resolve_login_shell(&self, path: &OsString, cwd: &Path) -> Result<PathBuf, ProcessError> {
        #[cfg(unix)]
        {
            if let Some(shell) = self.core_env("SHELL") {
                let candidate = PathBuf::from(shell);
                if !shell.is_empty() && candidate.is_file() {
                    return Ok(candidate);
                }
            }
            let fallback = PathBuf::from("/bin/sh");
            if fallback.is_file() {
                return Ok(fallback);
            }
            which::which_in("sh", Some(path), cwd)
                .map_err(|_| ProcessError::NotFound("no login shell found for `$SHELL`".into()))
        }
        #[cfg(windows)]
        {
            if let Some(comspec) = self.core_env("COMSPEC") {
                let candidate = PathBuf::from(comspec);
                if !comspec.is_empty() && candidate.is_file() {
                    return Ok(candidate);
                }
            }
            which::which_in("cmd.exe", Some(path), cwd)
                .map_err(|_| ProcessError::NotFound("no shell found for `$SHELL`".into()))
        }
    }

    /// Snapshots all tracked PTY sessions (sorted by id).
    pub fn list_ptys(&self) -> Vec<PtySessionInfo> {
        let mut list: Vec<PtySessionInfo> =
            lock(&self.inner.ptys).values().map(|s| s.info()).collect();
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list
    }

    /// Looks up a PTY session by id.
    pub fn get_pty(&self, id: &str) -> Option<Arc<PtySession>> {
        lock(&self.inner.ptys).get(id).cloned()
    }

    /// Number of currently running PTY sessions (included in `core.stats` `processes`).
    pub fn running_pty_count(&self) -> usize {
        lock(&self.inner.ptys)
            .values()
            .filter(|s| s.is_running())
            .count()
    }

    /// Closes a PTY session, terminating its child if still running and removing it.
    pub async fn close_pty(&self, id: &str) -> Result<(), ProcessError> {
        let session = lock(&self.inner.ptys)
            .remove(id)
            .ok_or_else(|| ProcessError::NotFound(format!("PTY session `{id}` not found")))?;
        session.close().await;
        Ok(())
    }

    /// Kills and removes every PTY session owned by `plugin` (called when the plugin is
    /// disabled or removed).
    pub async fn kill_plugin_ptys(&self, plugin: &str) {
        let victims: Vec<Arc<PtySession>> = {
            let mut ptys = lock(&self.inner.ptys);
            let ids: Vec<String> = ptys
                .iter()
                .filter(|(_, s)| s.plugin == plugin)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter().filter_map(|id| ptys.remove(&id)).collect()
        };
        for s in victims {
            s.close().await;
        }
    }

    /// Kills and removes every PTY session (called when the core stops).
    pub(super) async fn shutdown_ptys(&self) {
        let victims: Vec<Arc<PtySession>> =
            lock(&self.inner.ptys).drain().map(|(_, s)| s).collect();
        for s in victims {
            s.close().await;
        }
    }
}

impl PtySession {
    /// Session id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Owning plugin id.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Workspace id the session belongs to.
    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }

    /// Whether the child process has not yet exited or been closed.
    pub fn is_running(&self) -> bool {
        let st = lock(&self.state);
        !st.closed && st.exited.is_none()
    }

    /// Snapshot of this session's metadata and current status.
    pub fn info(&self) -> PtySessionInfo {
        let st = lock(&self.state);
        PtySessionInfo {
            id: self.id.clone(),
            plugin: self.plugin.clone(),
            workspace: self.workspace.clone(),
            program: self.program.clone(),
            title: self.title.clone(),
            cols: st.cols,
            rows: st.rows,
            running: !st.closed && st.exited.is_none(),
            exit_code: st.exited.and_then(|(_, c)| c),
            last_seq: st.next_seq,
        }
    }

    fn push_output(&self, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        {
            let mut st = lock(&self.state);
            st.next_seq += 1;
            let seq = st.next_seq;
            st.scrollback_bytes += data.len();
            st.scrollback.push_back(ScrollbackChunk { seq, data });
            while st.scrollback_bytes > self.scrollback_limit && st.scrollback.len() > 1 {
                if let Some(old) = st.scrollback.pop_front() {
                    st.scrollback_bytes = st.scrollback_bytes.saturating_sub(old.data.len());
                }
            }
        }
        self.changed.notify_waiters();
    }

    fn mark_exited(&self, code: Option<i32>) {
        {
            let mut st = lock(&self.state);
            if st.exited.is_none() {
                st.next_seq += 1;
                let seq = st.next_seq;
                st.exited = Some((seq, code));
            }
        }
        self.changed.notify_waiters();
    }

    /// Writes bytes to the PTY's input stream without blocking the async runtime.
    pub async fn write(self: &Arc<Self>, data: Vec<u8>) -> Result<(), ProcessError> {
        if data.len() > PTY_MAX_WRITE {
            return Err(ProcessError::InvalidArgument(format!(
                "write exceeds {PTY_MAX_WRITE} bytes"
            )));
        }
        let session = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let mut guard = lock(&session.writer);
            let w = guard
                .as_mut()
                .ok_or_else(|| ProcessError::InvalidArgument("PTY input is closed".into()))?;
            w.write_all(&data)
                .and_then(|()| w.flush())
                .map_err(|e| ProcessError::Io(format!("writing to pty: {e}")))
        })
        .await
        .map_err(|e| ProcessError::Io(format!("pty write task failed: {e}")))?
    }

    /// Resizes the PTY window without blocking the async runtime.
    pub async fn resize(self: &Arc<Self>, cols: u16, rows: u16) -> Result<(), ProcessError> {
        check_size(cols, rows)?;
        let session = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let guard = lock(&session.master);
            let m = guard
                .as_ref()
                .ok_or_else(|| ProcessError::InvalidArgument("PTY is closed".into()))?;
            m.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| ProcessError::Io(format!("resizing pty: {e}")))
        })
        .await
        .map_err(|e| ProcessError::Io(format!("pty resize task failed: {e}")))??;

        let mut st = lock(&self.state);
        st.cols = cols;
        st.rows = rows;
        Ok(())
    }

    /// Kills the child process (if running), drops the PTY handles, and wakes all
    /// subscribers so they stop cleanly.
    pub async fn close(self: &Arc<Self>) {
        {
            let mut st = lock(&self.state);
            st.closed = true;
        }
        let session = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || {
            let _ = lock(&session.killer).kill();
            lock(&session.writer).take();
            lock(&session.master).take();
        })
        .await;
        self.changed.notify_waiters();
    }

    /// Waits for and returns all buffered/live events with `seq > *cursor`, advancing
    /// `*cursor`. Returns `None` once the session has exited (or been closed) and every
    /// retained event has been delivered.
    pub async fn poll_after(&self, cursor: &mut u64) -> Option<Vec<PtyStreamEvent>> {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let st = lock(&self.state);
                let mut out = Vec::new();
                for chunk in &st.scrollback {
                    if chunk.seq > *cursor {
                        *cursor = chunk.seq;
                        out.push(PtyStreamEvent::Output {
                            seq: chunk.seq,
                            data: chunk.data.clone(),
                        });
                    }
                }
                if let Some((exit_seq, code)) = st.exited
                    && exit_seq > *cursor
                {
                    *cursor = exit_seq;
                    out.push(PtyStreamEvent::Exited {
                        seq: exit_seq,
                        code,
                    });
                }
                if !out.is_empty() {
                    return Some(out);
                }
                if st.closed || st.exited.is_some() {
                    return None;
                }
            }
            notified.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::SupervisorConfig;

    fn test_shell() -> (&'static str, Vec<String>) {
        #[cfg(unix)]
        {
            ("sh", vec!["-s".into()])
        }
        #[cfg(windows)]
        {
            ("cmd.exe", vec!["/Q".into()])
        }
    }

    #[test]
    fn conpty_s_start_up_query_is_taken_out_once_near_the_start() {
        let mut first = b"\x1b[?9001h\x1b[6nhello".to_vec();
        assert!(answer_startup_query(&mut first, 0));
        assert_eq!(first, b"\x1b[?9001hhello");
        // A program's own query later in the session is left for the terminal.
        let mut later = b"\x1b[6n".to_vec();
        assert!(!answer_startup_query(&mut later, STARTUP_WINDOW));
        assert_eq!(later, b"\x1b[6n");
        let mut none = b"plain output".to_vec();
        assert!(!answer_startup_query(&mut none, 0));
        assert_eq!(none, b"plain output");
    }

    fn grants_for(programs: &[&str]) -> Grants {
        Grants {
            pty: programs.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        }
    }

    async fn collect_until_contains(
        session: &Arc<PtySession>,
        cursor: &mut u64,
        needle: &str,
    ) -> String {
        let mut buf = String::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        while !buf.contains(needle) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let batch = tokio::time::timeout(remaining, session.poll_after(cursor))
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {needle:?}; got {buf:?}"));
            let Some(events) = batch else {
                panic!("PTY ended before {needle:?}; got {buf:?}");
            };
            for ev in events {
                if let PtyStreamEvent::Output { data, .. } = ev {
                    buf.push_str(&String::from_utf8_lossy(&data));
                }
            }
        }
        buf
    }

    #[tokio::test]
    async fn pty_checks_permission_cwd_and_env() {
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(SupervisorConfig::from_process());
        let (shell, _) = test_shell();

        // Missing grant.
        let denied = sup
            .open_pty(
                &PtyContext {
                    plugin: "test.term",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &Grants::default(),
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: shell.into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(denied, ProcessError::PermissionDenied(_)),
            "{denied}"
        );

        // Non-bare program path.
        let grants = grants_for(&["/bin/sh", shell]);
        let denied = sup
            .open_pty(
                &PtyContext {
                    plugin: "test.term",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: "/bin/sh".into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(denied, ProcessError::PermissionDenied(_)),
            "{denied}"
        );

        // cwd outside workspace.
        let denied = sup
            .open_pty(
                &PtyContext {
                    plugin: "test.term",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: shell.into(),
                    args: vec![],
                    cwd: Some(outside.path().display().to_string()),
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(denied, ProcessError::PermissionDenied(_)),
            "{denied}"
        );

        // Refused LD_PRELOAD env.
        let denied = sup
            .open_pty(
                &PtyContext {
                    plugin: "test.term",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: shell.into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![("LD_PRELOAD".into(), "/tmp/evil.so".into())],
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(denied, ProcessError::PermissionDenied(_)),
            "{denied}"
        );
    }

    #[tokio::test]
    async fn pty_write_resize_reattach_and_exit() {
        let ws = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(SupervisorConfig::from_process());
        let (shell, args) = test_shell();
        let grants = grants_for(&[shell, "$SHELL"]);
        let ws_id = WorkspaceId::from(ulid::Ulid::generate().to_string());

        let info = sup
            .open_pty(
                &PtyContext {
                    plugin: "test.term",
                    workspace: ws_id.clone(),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: shell.into(),
                    args,
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: Some("Test shell".into()),
                    env: vec![("KUMIKIT_PTY_TEST".into(), "ok".into())],
                },
            )
            .await
            .unwrap();
        assert_eq!(info.title, "Test shell");
        assert_eq!(info.cols, 80);
        assert_eq!(info.rows, 24);
        assert!(info.running);
        assert_eq!(sup.running_pty_count(), 1);

        let session = sup.get_pty(&info.id).unwrap();
        let mut cursor = 0u64;

        // First command & output.
        session
            .write(b"echo KUMIKIT_FIRST_MARKER\r\n".to_vec())
            .await
            .unwrap();
        let first = collect_until_contains(&session, &mut cursor, "KUMIKIT_FIRST_MARKER").await;
        assert!(first.contains("KUMIKIT_FIRST_MARKER"));
        let saved_cursor = cursor;

        // Resize works and updates metadata.
        session.resize(110, 34).await.unwrap();
        let resized = session.info();
        assert_eq!((resized.cols, resized.rows), (110, 34));

        // Simulate client disconnect: write while nobody is polling, then reattach from
        // `saved_cursor` and verify only the newer output arrives (no duplicates).
        session
            .write(b"echo KUMIKIT_SECOND_MARKER\r\nexit 0\r\n".to_vec())
            .await
            .unwrap();

        let mut reattach_cursor = saved_cursor;
        let mut second = String::new();
        let mut saw_exit = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        while !saw_exit {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let Ok(Some(events)) =
                tokio::time::timeout(remaining, session.poll_after(&mut reattach_cursor)).await
            else {
                break;
            };
            for ev in events {
                match ev {
                    PtyStreamEvent::Output { data, .. } => {
                        second.push_str(&String::from_utf8_lossy(&data));
                    }
                    PtyStreamEvent::Exited { code, .. } => {
                        assert_eq!(code, Some(0));
                        saw_exit = true;
                    }
                }
            }
        }
        assert!(
            second.contains("KUMIKIT_SECOND_MARKER"),
            "missing second marker; got {second:?}"
        );
        assert!(saw_exit, "expected Exited event after `exit 0`");
        assert!(!session.is_running());

        // Full replay from cursor 0 still has scrollback.
        let mut replay = 0u64;
        let replayed = session.poll_after(&mut replay).await.unwrap();
        let all: String = replayed
            .iter()
            .filter_map(|e| match e {
                PtyStreamEvent::Output { data, .. } => {
                    Some(String::from_utf8_lossy(data).into_owned())
                }
                _ => None,
            })
            .collect();
        assert!(all.contains("KUMIKIT_FIRST_MARKER"));
        assert!(all.contains("KUMIKIT_SECOND_MARKER"));

        sup.close_pty(&info.id).await.unwrap();
        assert!(sup.list_ptys().is_empty());
    }

    #[tokio::test]
    async fn kill_plugin_ptys_only_closes_that_plugins_sessions() {
        let ws = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(SupervisorConfig::from_process());
        let grants = grants_for(&["$SHELL"]);

        let a = sup
            .open_pty(
                &PtyContext {
                    plugin: "plugin.a",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: "$SHELL".into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
            )
            .await
            .unwrap();
        let b = sup
            .open_pty(
                &PtyContext {
                    plugin: "plugin.b",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                PtyOpenRequest {
                    program: "$SHELL".into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
            )
            .await
            .unwrap();

        sup.kill_plugin_ptys("plugin.a").await;
        assert!(sup.get_pty(&a.id).is_none());
        assert!(sup.get_pty(&b.id).is_some());

        sup.shutdown().await;
        assert!(sup.list_ptys().is_empty());
    }

    #[test]
    fn pty_env_defaults_term_and_colorterm_and_overrides_dumb_term() {
        let ws = tempfile::tempdir().unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut cfg = SupervisorConfig::from_process();
        cfg.env = vec![
            (OsString::from("PATH"), path.clone()),
            (OsString::from("TERM"), OsString::from("dumb")),
        ];
        let sup = Supervisor::new(cfg);
        let grants = grants_for(&["$SHELL"]);
        let checked = sup
            .check_pty(
                &PtyContext {
                    plugin: "plugin.term",
                    workspace: WorkspaceId::from(ulid::Ulid::generate().to_string()),
                    grants: &grants,
                    workspaces: &[ws.path().to_path_buf()],
                },
                &PtyOpenRequest {
                    program: "$SHELL".into(),
                    args: vec![],
                    cwd: None,
                    cols: 80,
                    rows: 24,
                    title: None,
                    env: vec![],
                },
                &path,
            )
            .unwrap();
        let term = checked
            .env
            .iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("TERM"))
            .map(|(_, v)| v.to_string_lossy().into_owned());
        let colorterm = checked
            .env
            .iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("COLORTERM"))
            .map(|(_, v)| v.to_string_lossy().into_owned());
        assert_eq!(term.as_deref(), Some("xterm-256color"));
        assert_eq!(colorterm.as_deref(), Some("truecolor"));
    }
}
