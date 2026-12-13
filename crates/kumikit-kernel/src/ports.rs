//! The TCP ports listening on the core's machine (`proxy.listeners`, ADR 0051), for a
//! client to offer as pages to open. Only loopback and wildcard addresses count: a port
//! there is one the port proxy can reach.
//!
//! Linux reads `/proc/net/tcp{,6}` and maps socket inodes to processes through
//! `/proc/<pid>/fd`; macOS runs `lsof` through the process supervisor; Windows asks
//! `GetExtendedTcpTable`. The parsers are plain functions so every platform tests them.

use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use kumikit_protocol::methods::PortListener;

use crate::error::{KernelError, KernelResult};
use crate::kernel::Kernel;

/// Most listeners reported.
pub const MAX_LISTENERS: usize = 512;

/// One listening socket as a platform reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listening {
    /// Its address.
    pub address: IpAddr,
    /// Its port.
    pub port: u16,
    /// The owning process, if known.
    pub pid: Option<u32>,
    /// The process's name, if known.
    pub process: Option<String>,
}

/// Whether the port proxy can reach a socket on `address`: loopback, or every address.
pub fn reachable(address: &IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => a.is_loopback() || a.is_unspecified(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => v4.is_loopback() || v4.is_unspecified(),
            None => a.is_loopback() || a.is_unspecified(),
        },
    }
}

/// The reachable listeners, one per port (preferring one with a known process, then
/// IPv4), lowest port first, at most [`MAX_LISTENERS`].
pub fn dedupe(all: Vec<Listening>) -> Vec<PortListener> {
    let mut by_port: BTreeMap<u16, Listening> = BTreeMap::new();
    for l in all.into_iter().filter(|l| reachable(&l.address)) {
        let better = |old: &Listening| {
            (l.pid.is_some() && old.pid.is_none())
                || (l.pid.is_some() == old.pid.is_some()
                    && l.address.is_ipv4()
                    && old.address.is_ipv6())
        };
        match by_port.get(&l.port) {
            Some(old) if !better(old) => {}
            _ => {
                by_port.insert(l.port, l);
            }
        }
    }
    by_port
        .into_values()
        .take(MAX_LISTENERS)
        .map(|l| PortListener {
            port: l.port,
            address: match l.address {
                IpAddr::V6(a) => a
                    .to_ipv4_mapped()
                    .map_or(a.to_string(), |v4| v4.to_string()),
                a => a.to_string(),
            },
            pid: l.pid,
            process: l.process,
        })
        .collect()
}

/// Listening sockets in a `/proc/net/tcp` or `/proc/net/tcp6` table: address, port and
/// socket inode.
pub fn parse_proc_net(text: &str, v6: bool) -> Vec<(IpAddr, u16, u64)> {
    const LISTEN: &str = "0A";
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(state), Some(inode)) = (fields.get(1), fields.get(3), fields.get(9))
        else {
            continue;
        };
        if *state != LISTEN {
            continue;
        }
        let Some((addr, port)) = local.split_once(':') else {
            continue;
        };
        let (Ok(port), Ok(inode)) = (u16::from_str_radix(port, 16), inode.parse::<u64>()) else {
            continue;
        };
        let address = if v6 {
            proc_v6(addr).map(IpAddr::V6)
        } else {
            u32::from_str_radix(addr, 16)
                .ok()
                // The kernel prints the address in host byte order (little-endian here).
                .map(|n| IpAddr::V4(Ipv4Addr::from(n.swap_bytes())))
        };
        if let Some(address) = address {
            out.push((address, port, inode));
        }
    }
    out
}

/// A `/proc/net/tcp6` address: four 32-bit words, each in host byte order.
fn proc_v6(hex: &str) -> Option<Ipv6Addr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (i, chunk) in bytes.chunks_mut(4).enumerate() {
        let word = u32::from_str_radix(hex.get(i * 8..i * 8 + 8)?, 16).ok()?;
        chunk.copy_from_slice(&word.swap_bytes().to_be_bytes());
    }
    Some(Ipv6Addr::from(bytes))
}

/// The listeners in `lsof -nP -iTCP -sTCP:LISTEN -FpcPn` output: `p<pid>`, `c<command>`,
/// then one `n<address>:<port>` per socket.
pub fn parse_lsof(text: &str) -> Vec<Listening> {
    let mut out = Vec::new();
    let (mut pid, mut command) = (None, None);
    for line in text.lines() {
        let (tag, value) = line.split_at(line.len().min(1));
        match tag {
            "p" => {
                pid = value.parse::<u32>().ok();
                command = None;
            }
            "c" => command = Some(value.to_owned()),
            "n" => {
                let Some((addr, port)) = value.rsplit_once(':') else {
                    continue;
                };
                let addr = addr.trim_start_matches('[').trim_end_matches(']');
                let address = match addr {
                    "*" => Some(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
                    a => a.parse::<IpAddr>().ok(),
                };
                if let (Some(address), Ok(port)) = (address, port.parse::<u16>()) {
                    out.push(Listening {
                        address,
                        port,
                        pid,
                        process: command.clone(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// Linux: the tables in `/proc/net`, with the processes of this user found by inode.
#[cfg(target_os = "linux")]
fn scan() -> std::io::Result<Vec<Listening>> {
    let mut sockets = Vec::new();
    for (file, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        match std::fs::read_to_string(file) {
            Ok(text) => sockets.extend(parse_proc_net(&text, v6)),
            // No IPv6 on this machine.
            Err(e) if v6 && e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let mut owners: HashMap<u64, u32> = HashMap::new();
    if !sockets.is_empty() {
        let wanted: std::collections::HashSet<u64> = sockets.iter().map(|s| s.2).collect();
        for entry in std::fs::read_dir("/proc")?.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            // Other users' processes cannot be read; they stay without a name.
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(target) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let inode = target
                    .to_str()
                    .and_then(|t| t.strip_prefix("socket:["))
                    .and_then(|t| t.strip_suffix(']'))
                    .and_then(|t| t.parse::<u64>().ok());
                if let Some(inode) = inode.filter(|i| wanted.contains(i)) {
                    owners.entry(inode).or_insert(pid);
                }
            }
        }
    }
    Ok(sockets
        .into_iter()
        .map(|(address, port, inode)| {
            let pid = owners.get(&inode).copied();
            let process = pid.and_then(|p| {
                std::fs::read_to_string(format!("/proc/{p}/comm"))
                    .ok()
                    .map(|c| c.trim_end().to_owned())
            });
            Listening {
                address,
                port,
                pid,
                process,
            }
        })
        .collect())
}

/// Windows: the IPv4 and IPv6 listener tables with their owning processes.
#[cfg(windows)]
#[allow(unsafe_code)]
fn scan() -> std::io::Result<Vec<Listening>> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    /// The table for one address family, as raw bytes.
    fn table(family: u32) -> std::io::Result<Vec<u8>> {
        let mut size: u32 = 0;
        // SAFETY: a null buffer with size 0 only asks for the needed size.
        let first = unsafe {
            GetExtendedTcpTable(
                std::ptr::null_mut(),
                &mut size,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR {
            return Err(std::io::Error::from_raw_os_error(first as i32));
        }
        for _ in 0..4 {
            // Room for a few more rows that may appear between the two calls; `u32` so
            // the buffer is aligned for the table's fields.
            let mut buf = vec![0u32; (size as usize).div_ceil(4) + 64];
            size = (buf.len() * 4) as u32;
            // SAFETY: `buf` holds `size` writable bytes, aligned for the table.
            let r = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            if r == NO_ERROR {
                let bytes: Vec<u8> = buf.iter().flat_map(|w| w.to_ne_bytes()).collect();
                return Ok(bytes);
            }
            if r != ERROR_INSUFFICIENT_BUFFER {
                return Err(std::io::Error::from_raw_os_error(r as i32));
            }
        }
        Err(std::io::Error::other("the TCP table kept growing"))
    }

    fn rows<T: Copy>(bytes: &[u8]) -> Vec<T> {
        // The table is `dwNumEntries: u32` followed by the rows, aligned to 4 bytes.
        let Some(count) = bytes
            .get(..4)
            .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        else {
            return Vec::new();
        };
        let size = std::mem::size_of::<T>();
        (0..count as usize)
            .filter_map(|i| {
                let start = 4 + i * size;
                let row = bytes.get(start..start + size)?;
                // SAFETY: `row` has exactly `size_of::<T>()` bytes of a row the API wrote;
                // `read_unaligned` needs no alignment.
                Some(unsafe { std::ptr::read_unaligned(row.as_ptr().cast::<T>()) })
            })
            .collect()
    }

    fn name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        // SAFETY: plain calls with a handle we close; the buffer outlives the call.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit('\\').next().map(str::to_owned)
        }
    }

    let port = |p: u32| u16::from_be((p & 0xffff) as u16);
    let mut out = Vec::new();
    for r in rows::<MIB_TCPROW_OWNER_PID>(&table(AF_INET as u32)?) {
        out.push(Listening {
            // `dwLocalAddr` is in network byte order.
            address: IpAddr::V4(Ipv4Addr::from(u32::from_be(r.dwLocalAddr))),
            port: port(r.dwLocalPort),
            pid: Some(r.dwOwningPid).filter(|p| *p != 0),
            process: name(r.dwOwningPid),
        });
    }
    for r in rows::<MIB_TCP6ROW_OWNER_PID>(&table(AF_INET6 as u32)?) {
        out.push(Listening {
            address: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
            port: port(r.dwLocalPort),
            pid: Some(r.dwOwningPid).filter(|p| *p != 0),
            process: name(r.dwOwningPid),
        });
    }
    Ok(out)
}

impl Kernel {
    /// The TCP ports listening on loopback or wildcard addresses of this machine
    /// (`proxy.listeners`).
    pub async fn listening_ports(&self) -> KernelResult<Vec<PortListener>> {
        #[cfg(any(target_os = "linux", windows))]
        {
            let all = tokio::task::spawn_blocking(scan)
                .await
                .map_err(|e| KernelError::Io(e.to_string()))?
                .map_err(|e| KernelError::Io(format!("cannot list the listening ports: {e}")))?;
            Ok(dedupe(all))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let out = self.run_lsof().await?;
            Ok(dedupe(parse_lsof(&out)))
        }
    }

    /// macOS and other Unixes: `lsof`, through the process supervisor.
    #[cfg(not(any(target_os = "linux", windows)))]
    async fn run_lsof(&self) -> KernelResult<String> {
        use std::collections::BTreeSet;

        use crate::grants::Grants;
        use crate::process::{OwnerId, ProcessError, SpawnContext, SpawnRequest};

        const MAX_OUT: usize = 4 << 20;
        let owner = OwnerId(format!("kernel-lsof-{}", self.new_id()));
        let grants = Grants {
            spawn: BTreeSet::from(["lsof".to_owned()]),
            ..Default::default()
        };
        let workspaces = [std::env::temp_dir()];
        let no_secret = |_: &str| None;
        let ctx = SpawnContext {
            plugin: "kernel",
            grants_from: "kernel",
            owner: &owner,
            grants: &grants,
            workspaces: &workspaces,
            secret: &no_secret,
        };
        let req = SpawnRequest {
            program: "lsof".into(),
            args: ["-nP", "-iTCP", "-sTCP:LISTEN", "-FpcPn"]
                .map(str::to_owned)
                .to_vec(),
            cwd: None,
            env: Vec::new(),
            secret_env: Vec::new(),
        };
        let child = self
            .inner
            .supervisor
            .spawn(&ctx, req)
            .await
            .map_err(|e| match e {
                ProcessError::NotFound(m) => KernelError::Unsupported(m),
                other => KernelError::Io(other.to_string()),
            })?;
        let run = async {
            child.close_stdin().await;
            let mut out = Vec::new();
            while let Some(chunk) = child.read_stdout(64 * 1024).await {
                let take = (MAX_OUT - out.len().min(MAX_OUT)).min(chunk.len());
                out.extend_from_slice(&chunk[..take]);
            }
            // `lsof` exits 1 when nothing matches; its output decides.
            child.wait().await;
            String::from_utf8_lossy(&out).into_owned()
        };
        let res = tokio::time::timeout(std::time::Duration::from_secs(10), run).await;
        self.inner.supervisor.kill_owner(&owner).await;
        res.map_err(|_| KernelError::Io("lsof took longer than 10 s".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_net_tables_are_read() {
        let v4 = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0
   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1435 0100007F:C000 01 00000000:00000000 00:00000000 00000000  1000        0 4444 1 0000000000000000 100 0 0 10 0
   3: 0B01A8C0:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4545 1 0000000000000000 100 0 0 10 0
";
        let got = parse_proc_net(v4, false);
        assert_eq!(
            got,
            [
                (IpAddr::V4(Ipv4Addr::LOCALHOST), 5173, 4242),
                (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8080, 4343),
                (IpAddr::V4(Ipv4Addr::new(192, 168, 1, 11)), 22, 4545),
            ]
        );
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:0BB8 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5151 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:1F91 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5252 1 0000000000000000 100 0 0 10 0
";
        let got = parse_proc_net(v6, true);
        assert_eq!(
            got,
            [
                (IpAddr::V6(Ipv6Addr::LOCALHOST), 3000, 5151),
                (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 8081, 5252),
            ]
        );
    }

    #[test]
    fn lsof_output_is_read() {
        let out = "p501\ncnode\nn127.0.0.1:5173\nn[::1]:5173\np77\ncpython3\nn*:8000\np90\ncsshd\nn192.168.1.11:22\n";
        let got = parse_lsof(out);
        assert_eq!(got.len(), 4);
        assert_eq!(got[0].pid, Some(501));
        assert_eq!(got[0].process.as_deref(), Some("node"));
        assert_eq!(got[1].address, IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!(got[2].address, IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(got[2].port, 8000);
    }

    #[test]
    fn only_reachable_ports_are_kept_once_each() {
        let l = |address: IpAddr, port, pid: Option<u32>| Listening {
            address,
            port,
            pid,
            process: pid.map(|_| "node".to_owned()),
        };
        let mapped: Ipv6Addr = "::ffff:127.0.0.1".parse().unwrap();
        let got = dedupe(vec![
            l(IpAddr::V6(Ipv6Addr::LOCALHOST), 5173, None),
            l(IpAddr::V4(Ipv4Addr::LOCALHOST), 5173, Some(1)),
            l(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 11)), 22, Some(2)),
            l(IpAddr::V6(mapped), 3000, None),
            l(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 80, None),
        ]);
        let ports: Vec<(u16, &str, Option<u32>)> = got
            .iter()
            .map(|p| (p.port, p.address.as_str(), p.pid))
            .collect();
        assert_eq!(
            ports,
            [
                (80, "::", None),
                (3000, "127.0.0.1", None),
                (5173, "127.0.0.1", Some(1)),
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_port_this_test_opens_is_listed_with_its_process() {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::open(crate::KernelConfig::new(dir.path().join("core.sqlite")))
            .await
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ports = kernel.listening_ports().await.unwrap();
        let mine = ports.iter().find(|p| p.port == port).expect("listed");
        assert_eq!(mine.address, "127.0.0.1");
        assert_eq!(mine.pid, Some(std::process::id()));
        assert!(mine.process.is_some());
        drop(listener);
    }
}
