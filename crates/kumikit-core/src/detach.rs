//! Starting a core that outlives whoever started it: `kumikit bridge --start` and the
//! restart after `core.update.apply`.

use std::process::{Child, Command};

/// Spawns `cmd` detached: in its own session on Unix, so closing an SSH channel (SIGHUP) or
/// the caller's process group never stops it; out of the caller's job object and console
/// on Windows.
pub fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid(2)` is async-signal-safe (POSIX) and makes no allocations.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid().map_err(std::io::Error::from)?;
                Ok(())
            });
        }
        cmd.spawn()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Leave the caller's job object if there is one (a terminal or a test runner), so
        // closing the caller does not kill the core. A job that forbids breaking away
        // refuses the flag; start inside it then.
        let base = CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW;
        match cmd.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB).spawn() {
            Ok(c) => Ok(c),
            Err(_) => cmd.creation_flags(base).spawn(),
        }
    }
}
