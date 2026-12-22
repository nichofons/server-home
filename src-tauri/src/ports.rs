//! Which ports are being listened on, and by which process, from Windows' own table.

use std::{
    collections::HashMap,
    ffi::c_void,
    io,
    os::windows::process::CommandExt,
    process::Command,
    ptr, thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
};

use crate::process::CREATE_NO_WINDOW;

const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// Listening port → process id. Includes IPv6, as Vite often listens only there.
pub type Listeners = HashMap<u16, u32>;

pub fn listeners() -> Result<Listeners, String> {
    let read = || -> io::Result<Listeners> {
        let mut found = Listeners::new();
        let v6 = table(u32::from(AF_INET6))?;
        // SAFETY: Windows filled the buffer with this table type, and `table` checked its length.
        unsafe {
            let t = v6.as_ptr().cast::<MIB_TCP6TABLE_OWNER_PID>();
            let rows = ptr::addr_of!((*t).table).cast::<MIB_TCP6ROW_OWNER_PID>();
            for i in 0..(*t).dwNumEntries as usize {
                let row = rows.add(i).read();
                found.insert(port(row.dwLocalPort), row.dwOwningPid);
            }
        }
        let v4 = table(u32::from(AF_INET))?;
        // SAFETY: as above.
        unsafe {
            let t = v4.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
            let rows = ptr::addr_of!((*t).table).cast::<MIB_TCPROW_OWNER_PID>();
            for i in 0..(*t).dwNumEntries as usize {
                let row = rows.add(i).read();
                found.insert(port(row.dwLocalPort), row.dwOwningPid);
            }
        }
        Ok(found)
    };
    read().map_err(|e| format!("could not read the port table: {e}"))
}

/// The port is stored in network byte order in the low 16 bits.
fn port(raw: u32) -> u16 {
    u16::from_be(raw as u16)
}

/// The raw table for one address family. `u32`s, to be aligned for the table structs.
fn table(family: u32) -> io::Result<Vec<u32>> {
    let mut bytes = 16 * 1024;
    loop {
        let mut buffer = vec![0u32; (bytes as usize).div_ceil(4)];
        bytes = (buffer.len() * 4) as u32;
        // SAFETY: `bytes` is the size of `buffer`.
        let result = unsafe {
            GetExtendedTcpTable(
                buffer.as_mut_ptr().cast::<c_void>(),
                &mut bytes,
                0,
                family,
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match result {
            NO_ERROR => return Ok(buffer),
            // `bytes` is now the size needed. Add some, as the table can grow in between.
            ERROR_INSUFFICIENT_BUFFER => bytes += 4096,
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}

pub fn port_open(port: u16) -> Result<bool, String> {
    Ok(listeners()?.contains_key(&port))
}

/// Waits for a stopped server's port to be free: Windows can keep it open for a moment after the
/// processes have gone.
pub fn wait_until_closed(port: u16) -> Result<(), String> {
    let deadline = Instant::now() + CLOSE_TIMEOUT;
    while port_open(port)? {
        if Instant::now() > deadline {
            return Err(format!("port {port} is still in use"));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Owner {
    pub pid: u32,
    pub name: String,
    pub command: String,
}

/// The process listening on the port, if any.
pub fn owner(port: u16) -> Result<Option<Owner>, String> {
    let Some(&pid) = listeners()?.get(&port) else {
        return Ok(None);
    };
    let id = Pid::from_u32(pid);
    let mut system = System::new().map_err(|e| e.to_string())?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let process = system.process(id);
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    Ok(Some(Owner {
        pid,
        name: process.map_or_else(|| "unknown process".into(), |p| text(p.name())),
        command: process.map_or_else(String::new, |p| {
            p.cmd()
                .iter()
                .map(|a| text(a))
                .collect::<Vec<_>>()
                .join(" ")
        }),
    }))
}

/// Ends the process and its children, but only if it still holds the port.
pub fn end_owner(port: u16, pid: u32) -> Result<(), String> {
    match listeners()?.get(&port) {
        None => return Ok(()),
        Some(&now) if now != pid => {
            return Err(format!(
                "another process has taken port {port}, so nothing was stopped"
            ));
        }
        Some(_) => {}
    }
    let out = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("could not run taskkill: {e}"))?;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        return Err(format!("could not stop process {pid}: {}", error.trim()));
    }
    wait_until_closed(port)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn finds_ipv4_and_ipv6_only_listeners() {
        for address in ["127.0.0.1:0", "[::1]:0", "0.0.0.0:0"] {
            let listener = TcpListener::bind(address).unwrap();
            let port = listener.local_addr().unwrap().port();
            assert_eq!(
                listeners().unwrap().get(&port),
                Some(&std::process::id()),
                "{address}"
            );
            let owner = owner(port).unwrap().unwrap();
            assert!(owner.name.starts_with("server_home"), "{owner:?}");
            assert!(owner.command.contains("server_home"), "{owner:?}");
            drop(listener);
            assert!(!port_open(port).unwrap(), "{address}");
        }
    }

    #[test]
    fn refuses_to_end_a_process_that_does_not_hold_the_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(
            end_owner(port, 4)
                .unwrap_err()
                .contains("nothing was stopped")
        );
        assert!(port_open(port).unwrap());
    }
}
