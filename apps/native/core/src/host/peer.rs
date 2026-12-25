//! Match both ends of a loopback connection before comparing Windows account SIDs.
use std::{net::SocketAddr, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE},
    NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS},
    Networking::WinSock::AF_INET,
    Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
    System::Pipes::GetNamedPipeServerProcessId,
    System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
};

fn process(client: SocketAddr, server: SocketAddr) -> Option<u32> {
    let (SocketAddr::V4(client), SocketAddr::V4(server)) = (client, server) else { return None };
    let mut bytes = 0;
    let mut table = Vec::<u32>::new();
    for _ in 0..3 {
        let data = if table.is_empty() { ptr::null_mut() } else { table.as_mut_ptr().cast() };
        // SAFETY: the first call measures the buffer, subsequent calls have at least bytes allocated.
        match unsafe { GetExtendedTcpTable(data, &mut bytes, 0, AF_INET.into(), TCP_TABLE_OWNER_PID_CONNECTIONS, 0) } {
            ERROR_INSUFFICIENT_BUFFER => table.resize((bytes as usize).div_ceil(4), 0),
            0 => {
                let (count, rows) = table.split_first()?;
                for words in rows.chunks_exact(size_of::<MIB_TCPROW_OWNER_PID>() / 4).take(*count as usize) {
                    // SAFETY: a full row, consisting entirely of DWORDs.
                    let row = unsafe { words.as_ptr().cast::<MIB_TCPROW_OWNER_PID>().read_unaligned() };
                    if row.dwLocalAddr == u32::from_ne_bytes(client.ip().octets())
                        && row.dwRemoteAddr == u32::from_ne_bytes(server.ip().octets())
                        && row.dwLocalPort == u32::from(client.port().to_be())
                        && row.dwRemotePort == u32::from(server.port().to_be())
                    {
                        return Some(row.dwOwningPid);
                    }
                }
                return None;
            }
            _ => return None,
        }
    }
    None
}

fn user(process: HANDLE) -> Option<Vec<usize>> {
    let mut token = ptr::null_mut();
    // SAFETY: a successful call transfers one handle. TokenUser writes its SID into our aligned buffer.
    unsafe {
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut bytes = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, ptr::null_mut(), 0, &mut bytes);
        if (bytes as usize) < size_of::<TOKEN_USER>() {
            return None;
        }
        let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
        (GetTokenInformation(token.as_raw_handle(), TokenUser, buffer.as_mut_ptr().cast(), bytes, &mut bytes) != 0).then_some(buffer)
    }
}

pub fn same_user(client: SocketAddr, server: SocketAddr) -> Option<bool> {
    let pid = process(client, server)?;
    runs_as_us(pid, || process(client, server) == Some(pid))
}

/// Whether the process that made a named pipe belongs to this user.
pub fn owns_pipe(pipe: &std::fs::File) -> Option<bool> {
    let server = || {
        let mut pid = 0;
        // SAFETY: the handle is open for as long as `pipe` is borrowed.
        (unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } != 0).then_some(pid)
    };
    let pid = server()?;
    runs_as_us(pid, || server() == Some(pid))
}

/// `still` is asked once the process can no longer hand its number on.
fn runs_as_us(pid: u32, still: impl Fn() -> bool) -> Option<bool> {
    // SAFETY: the process handle pins the PID. Both token buffers remain alive while comparing their SIDs.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(handle);
        let peer = user(handle.as_raw_handle())?;
        let own = user(GetCurrentProcess())?;
        let sid = |user: &[usize]| (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        Some(still() && EqualSid(sid(&peer), sid(&own)) != 0)
    }
}
