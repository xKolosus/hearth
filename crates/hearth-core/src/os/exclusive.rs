//! A listening socket that no other program can share: on Windows another program of the same person could otherwise
//! listen at the same address and take some of its connections.

use std::io;
use std::net::{SocketAddr, TcpListener};

/// Listens at `addr`, which nobody else may then use, whatever they ask Windows for.
#[cfg(windows)]
pub fn listen_alone(addr: SocketAddr) -> io::Result<TcpListener> {
    use std::os::windows::io::{AsRawSocket, FromRawSocket};
    use std::sync::Once;

    const STREAM: i32 = 1;
    const TCP: i32 = 6;
    /// `WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT`, as the standard library asks for.
    const FLAGS: u32 = 0x01 | 0x80;
    const NONE: usize = usize::MAX;
    const SOL_SOCKET: i32 = 0xFFFF;
    /// `~SO_REUSEADDR`.
    const SO_EXCLUSIVEADDRUSE: i32 = !4;
    const IN_LINE: i32 = 128;

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAStartup(version: u16, about: *mut u64) -> i32;
        fn WSAGetLastError() -> i32;
        fn WSASocketW(family: i32, kind: i32, protocol: i32, info: *const u8, group: u32, flags: u32) -> usize;
        fn setsockopt(socket: usize, level: i32, option: i32, value: *const i32, length: i32) -> i32;
        fn bind(socket: usize, address: *const u8, length: i32) -> i32;
        fn listen(socket: usize, in_line: i32) -> i32;
    }

    static BEGIN: Once = Once::new();
    // `WSADATA` is 408 bytes.
    // SAFETY: the buffer is larger than what the call writes. Asking twice in a program is allowed.
    BEGIN.call_once(|| unsafe {
        WSAStartup(0x0202, [0u64; 64].as_mut_ptr());
    });

    // `sockaddr_in` or `sockaddr_in6`: the family, the port in network order, and the address in its place.
    let mut at = [0u8; 28];
    at[2..4].copy_from_slice(&addr.port().to_be_bytes());
    let (family, length) = match addr {
        SocketAddr::V4(v4) => {
            at[4..8].copy_from_slice(&v4.ip().octets());
            (2u16, 16)
        }
        SocketAddr::V6(v6) => {
            at[8..24].copy_from_slice(&v6.ip().octets());
            at[24..28].copy_from_slice(&v6.scope_id().to_ne_bytes());
            (23u16, 28)
        }
    };
    at[..2].copy_from_slice(&family.to_ne_bytes());

    // SAFETY: plain numbers, and no pointer that is read.
    let last = || io::Error::from_raw_os_error(unsafe { WSAGetLastError() });
    // SAFETY: the same.
    let socket = unsafe { WSASocketW(i32::from(family), STREAM, TCP, std::ptr::null(), 0, FLAGS) };
    if socket == NONE {
        return Err(last());
    }
    // SAFETY: the socket is new and belongs to nobody else. It is closed when `listener` is dropped.
    let listener = unsafe { TcpListener::from_raw_socket(socket as _) };
    let socket = listener.as_raw_socket() as usize;
    let yes = 1i32;
    // SAFETY: each pointer leads to as many bytes as its length says, for the time of its call.
    let done = unsafe {
        setsockopt(socket, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, &yes, 4) == 0 && bind(socket, at.as_ptr(), length) == 0 && listen(socket, IN_LINE) == 0
    };
    if done { Ok(listener) } else { Err(last()) }
}

/// No other system lets a second program in there.
#[cfg(not(windows))]
pub fn listen_alone(addr: SocketAddr) -> io::Result<TcpListener> {
    TcpListener::bind(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpStream;

    #[test]
    fn it_listens_alone_and_the_port_is_free_again_at_once() {
        for own in ["127.0.0.1:0", "[::1]:0"] {
            let first = listen_alone(own.parse().unwrap()).unwrap();
            let addr = first.local_addr().unwrap();
            assert!(addr.ip().is_loopback() && addr.port() != 0);
            let mut there = TcpStream::connect(addr).unwrap();
            let (mut here, _) = first.accept().unwrap();
            here.write_all(b"x").unwrap();
            assert_eq!(there.read(&mut [0; 4]).unwrap(), 1);
            let kind = listen_alone(addr).unwrap_err().kind();
            assert!(matches!(kind, ErrorKind::AddrInUse | ErrorKind::PermissionDenied), "{kind:?}");
            // A quick restart, with a connection of the last run still there.
            drop(first);
            listen_alone(addr).unwrap();
        }
        assert_eq!(listen_alone("192.0.2.7:0".parse().unwrap()).unwrap_err().kind(), ErrorKind::AddrNotAvailable);
    }
}
