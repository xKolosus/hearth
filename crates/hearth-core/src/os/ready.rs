//! Waiting on several listening sockets at once, on one thread and without waking for nothing.

use std::net::TcpListener;
use std::time::Duration;

/// Waits until somebody connects to one of `doors`, at most `for_at_most`. False: nobody did. After true, one of them
/// may have a connection to take; the sockets must not block then.
#[cfg(windows)]
pub fn wait_for_connection<'a>(doors: impl Iterator<Item = &'a TcpListener>, for_at_most: Duration) -> bool {
    use std::os::windows::io::AsRawSocket;

    /// `WSAPOLLFD`.
    #[repr(C)]
    struct Watched {
        socket: usize,
        events: i16,
        happened: i16,
    }
    /// `POLLRDNORM`.
    const TO_READ: i16 = 0x100;

    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAPoll(watched: *mut Watched, count: u32, ms: i32) -> i32;
    }

    let mut watched: Vec<Watched> = doors.map(|d| Watched { socket: d.as_raw_socket() as usize, events: TO_READ, happened: 0 }).collect();
    if watched.is_empty() {
        std::thread::sleep(for_at_most);
        return false;
    }
    // Rounded up: a wait that ends just before its time would be asked for again and again.
    let ms = for_at_most.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
    // SAFETY: the list is `count` long and outlives the call, and its sockets are open while `doors` is borrowed.
    let ready = unsafe { WSAPoll(watched.as_mut_ptr(), watched.len() as u32, ms) };
    if ready < 0 {
        // It cannot tell; whoever asks must not spin.
        std::thread::sleep(for_at_most.min(Duration::from_millis(50)));
    }
    ready != 0
}

/// Looks again shortly: no other system has a gateway yet.
#[cfg(not(windows))]
pub fn wait_for_connection<'a>(_doors: impl Iterator<Item = &'a TcpListener>, for_at_most: Duration) -> bool {
    std::thread::sleep(for_at_most.min(Duration::from_millis(50)));
    true
}
