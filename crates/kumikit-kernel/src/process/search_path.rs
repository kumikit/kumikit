//! Where the supervisor finds programs ([ADR 0043](../../../../docs/decisions/0043-login-shell-path-and-program-paths.md)):
//! the `PATH` of the user's login shell (Linux and macOS), and paths the user set for single
//! programs.
//!
//! A core started over SSH, by a service manager or by the desktop app has a minimal
//! `PATH`, without `~/.local/bin` or version managers (mise, nvm), which the user's shell
//! start-up files add. The supervisor asks the login shell once, the first time it starts
//! something, and caches the answer.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// How long the login shell may take to print its environment.
pub const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(any(unix, test))]
const BEGIN: &str = "__KUMIKIT_ENV_BEGIN__";
#[cfg(any(unix, test))]
const END: &str = "__KUMIKIT_ENV_END__";

/// The cached login shell `PATH` and the user's program paths. Lives in the supervisor.
#[derive(Debug)]
pub(super) struct SearchPath {
    /// Whether to ask the login shell (the core setting).
    enabled: Mutex<bool>,
    /// `Some(None)`: asked, and the core's own `PATH` is used.
    login: tokio::sync::Mutex<Option<Option<OsString>>>,
    /// (granting plugin, program) -> file.
    programs: Mutex<HashMap<(String, String), PathBuf>>,
    pub(super) timeout: Duration,
}

impl SearchPath {
    pub(super) fn new(timeout: Duration) -> Self {
        SearchPath {
            enabled: Mutex::new(true),
            login: tokio::sync::Mutex::new(None),
            programs: Mutex::new(HashMap::new()),
            timeout,
        }
    }

    pub(super) fn enabled(&self) -> bool {
        *super::lock(&self.enabled)
    }

    /// Turns the login shell on or off; forgets what it said.
    pub(super) fn set_enabled(&self, on: bool) {
        *super::lock(&self.enabled) = on;
        if let Ok(mut l) = self.login.try_lock() {
            *l = None;
        } else {
            // A resolution is running; it finishes with the old setting and is dropped
            // on the next change. Rare enough not to queue for.
            tracing::debug!("login shell PATH is being read; the new setting applies next time");
        }
    }

    /// The login shell `PATH`, asked once (`None` when off, unsupported or failed).
    pub(super) async fn login_path(&self, env: &[(OsString, OsString)]) -> Option<OsString> {
        if !self.enabled() || cfg!(windows) {
            return None;
        }
        let mut cached = self.login.lock().await;
        if let Some(v) = cached.as_ref() {
            return v.clone();
        }
        let found = read_login_path(env, self.timeout).await;
        *cached = Some(found.clone());
        found
    }

    /// The login shell `PATH` if it was asked for already: `Some(None)` when it was
    /// asked and gave nothing (or is off), `None` while it is unknown or being asked.
    pub(super) fn login_path_now(&self) -> Option<Option<OsString>> {
        if !self.enabled() || cfg!(windows) {
            return Some(None);
        }
        self.login.try_lock().ok().and_then(|l| l.clone())
    }

    pub(super) fn set_programs(&self, map: HashMap<(String, String), PathBuf>) {
        *super::lock(&self.programs) = map;
    }

    pub(super) fn program(&self, plugin: &str, program: &str) -> Option<PathBuf> {
        super::lock(&self.programs)
            .get(&(plugin.to_owned(), program.to_owned()))
            .cloned()
    }
}

/// Runs the login shell and returns the `PATH` it prints, if any.
#[cfg(unix)]
async fn read_login_path(env: &[(OsString, OsString)], timeout: Duration) -> Option<OsString> {
    use std::process::Stdio;
    let var = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let shell = var("SHELL")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let script = format!("echo {BEGIN}; env; echo {END}");
    let mut cmd = tokio::process::Command::new(&shell);
    cmd.args(["-l", "-i", "-c", &script])
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Start a new session so the child has no controlling terminal and leads its own
    // process group. With only `.process_group(0)`, an interactive shell (`bash -l -i`)
    // inherits the core's controlling terminal in a background process group and stops on
    // SIGTTIN/SIGTTOU when initializing job control, hanging until the timeout.
    // SAFETY: `setsid(2)` is async-signal-safe (POSIX) and makes no allocations.
    #[allow(unsafe_code)]
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid().map_err(std::io::Error::from)?;
            Ok(())
        });
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(shell = %shell.display(), error = %e, "cannot start the login shell; using the core's PATH");
            return None;
        }
    };
    let pgid = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw);
    let out = match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            tracing::warn!(shell = %shell.display(), error = %e, "the login shell failed; using the core's PATH");
            return None;
        }
        Err(_) => {
            if let Some(pgid) = pgid {
                let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
            }
            tracing::warn!(shell = %shell.display(), "the login shell took too long; using the core's PATH");
            return None;
        }
    };
    let found = parse_path(&String::from_utf8_lossy(&out.stdout));
    match &found {
        Some(p) => tracing::info!(shell = %shell.display(), path = %p, "PATH from the login shell"),
        None => {
            tracing::warn!(shell = %shell.display(), "the login shell printed no PATH; using the core's PATH")
        }
    }
    found.map(OsString::from)
}

#[cfg(windows)]
async fn read_login_path(_env: &[(OsString, OsString)], _timeout: Duration) -> Option<OsString> {
    None
}

/// The `PATH=` line between the markers of the login shell's output. Text that start-up
/// files print before or after is ignored.
#[cfg(any(unix, test))]
pub(super) fn parse_path(out: &str) -> Option<String> {
    let body = out.split_once(BEGIN)?.1;
    let body = body.split_once(END).map_or(body, |(b, _)| b);
    body.lines()
        .find_map(|l| l.strip_prefix("PATH="))
        .map(str::trim_end)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
}

/// Why a program path the user gave cannot be used for `program`.
pub fn check_program_path(program: &str, path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("`{}` is not an absolute path", path.display()));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !program_file_name_matches(program, name) {
        return Err(format!(
            "the file must be named `{program}`{}, not `{name}`",
            if cfg!(windows) {
                " (or .exe, .cmd, .bat)"
            } else {
                ""
            }
        ));
    }
    if !path.is_file() {
        return Err(format!("`{}` is not a file", path.display()));
    }
    Ok(())
}

fn program_file_name_matches(program: &str, name: &str) -> bool {
    if cfg!(windows) {
        let lower = name.to_ascii_lowercase();
        let p = program.to_ascii_lowercase();
        lower == p
            || [".exe", ".cmd", ".bat"]
                .iter()
                .any(|ext| lower == format!("{p}{ext}") || (p.ends_with(ext) && lower == p))
    } else {
        name == program
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_line_is_read_between_the_markers() {
        let out = format!(
            "Welcome!\nPATH=/noise\n{BEGIN}\nHOME=/home/u\nPATH=/home/u/.local/bin:/usr/bin\nX=1\n{END}\nbye\n"
        );
        assert_eq!(
            parse_path(&out).as_deref(),
            Some("/home/u/.local/bin:/usr/bin")
        );
        assert_eq!(parse_path("PATH=/x\n"), None, "no markers, nothing taken");
        assert_eq!(parse_path(&format!("{BEGIN}\nPATH=\n{END}")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_path_must_name_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copilot");
        std::fs::write(&file, "").unwrap();
        assert!(check_program_path("copilot", &file).is_ok());
        assert!(
            check_program_path("cursor-agent", &file)
                .unwrap_err()
                .contains("named")
        );
        assert!(check_program_path("copilot", Path::new("copilot")).is_err());
        assert!(check_program_path("copilot", &dir.path().join("x/copilot")).is_err());
    }

    #[test]
    fn windows_names_allow_the_usual_extensions() {
        if cfg!(windows) {
            assert!(program_file_name_matches("copilot", "copilot.exe"));
            assert!(program_file_name_matches("copilot", "COPILOT.CMD"));
            assert!(!program_file_name_matches("copilot", "copilot.ps1"));
        } else {
            assert!(!program_file_name_matches("copilot", "copilot.exe"));
        }
    }
}
