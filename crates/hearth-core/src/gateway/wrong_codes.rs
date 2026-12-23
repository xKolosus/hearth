//! Wrong pairing codes, counted for each open code (in `store`), for each address, and for everybody together. A wrong
//! code never keeps out the right one: what is counted together only stops codes that no open code resembles.

use super::limits::is_shared;
use super::MAX_PAIR_FAILURES;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Wrong codes from everybody together in [`WINDOW`]. Past it, a code that no open code resembles is refused unread.
pub const MAX_WRONG_CODES: usize = 20;
const WINDOW: Duration = Duration::from_secs(60);
const MAX_ADDRESSES: usize = 1024;

/// Wrong pairing codes of the last minute. Those tried on one open code are counted with that code, in `store`.
#[derive(Default)]
pub struct WrongCodes {
    all: Vec<Instant>,
    by_address: HashMap<IpAddr, Vec<Instant>>,
}

impl WrongCodes {
    fn forget_old(&mut self) {
        let recent = |t: &Instant| t.elapsed() < WINDOW;
        self.all.retain(recent);
        self.by_address.retain(|_, v| {
            v.retain(recent);
            !v.is_empty()
        });
    }

    /// Too many from this one address. Never true for an address that many share.
    pub fn too_many_from(&mut self, ip: IpAddr) -> bool {
        self.forget_old();
        self.by_address.get(&ip).is_some_and(|v| v.len() >= MAX_PAIR_FAILURES)
    }

    pub fn too_many_in_all(&mut self) -> bool {
        self.forget_old();
        self.all.len() >= MAX_WRONG_CODES
    }

    pub fn add(&mut self, ip: IpAddr) {
        let now = Instant::now();
        if self.all.len() < MAX_WRONG_CODES {
            self.all.push(now);
        }
        if is_shared(ip) {
            return;
        }
        if self.by_address.len() >= MAX_ADDRESSES && !self.by_address.contains_key(&ip) {
            let oldest = self.by_address.iter().min_by_key(|(_, v)| v.first().copied()).map(|(k, _)| *k);
            oldest.map(|k| self.by_address.remove(&k));
        }
        self.by_address.entry(ip).or_default().push(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn wrong_codes_count_by_address_only_where_an_address_is_one_caller() {
        let mut w = WrongCodes::default();
        for _ in 0..MAX_WRONG_CODES {
            assert!(!w.too_many_in_all() && !w.too_many_from(ip("127.0.0.1")));
            w.add(ip("127.0.0.1"));
        }
        assert!(w.too_many_in_all() && !w.too_many_from(ip("127.0.0.1")));
        for _ in 0..MAX_PAIR_FAILURES {
            assert!(!w.too_many_from(ip("10.0.0.7")));
            w.add(ip("10.0.0.7"));
        }
        assert!(w.too_many_from(ip("10.0.0.7")) && !w.too_many_from(ip("10.0.0.8")));
        for n in 0..MAX_ADDRESSES as u32 + 50 {
            w.add(IpAddr::V4(std::net::Ipv4Addr::from(0x0A01_0000 + n)));
        }
        assert!(w.by_address.len() <= MAX_ADDRESSES);
    }
}
