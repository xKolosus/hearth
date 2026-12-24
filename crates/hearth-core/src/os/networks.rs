//! The addresses of this PC's network adapters, and how the system marks the network each one is on. It only asks: no
//! setting of the system is changed.

use std::net::IpAddr;

/// What Windows calls the network an adapter is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkKind {
    /// The user, or their administrator, said that its devices can be trusted: at home, usually.
    Private,
    Public,
    /// A company's own network, or one that Windows says nothing about.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterAddress {
    pub ip: IpAddr,
    /// The adapter's description, which its driver gives ("Tailscale Tunnel").
    pub adapter: String,
    pub network: NetworkKind,
}

/// The addresses in use now, without those that change by themselves every day.
pub fn adapter_addresses() -> Result<Vec<AdapterAddress>, String> {
    imp::adapter_addresses()
}

#[cfg(not(windows))]
mod imp {
    /// Nothing says which networks are trusted here yet, so no address is offered.
    pub fn adapter_addresses() -> Result<Vec<super::AdapterAddress>, String> {
        Ok(Vec::new())
    }
}

#[cfg(windows)]
mod imp {
    use super::{AdapterAddress, NetworkKind};
    use core::ffi::{c_char, c_void, CStr};
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::ptr::null_mut;

    /// The start of `IP_ADAPTER_ADDRESSES_LH`, as far as it is read.
    #[repr(C)]
    struct Adapter {
        length: u32,
        index: u32,
        next: *const Adapter,
        name: *const c_char,
        first_unicast: *const Unicast,
        first_anycast: *const c_void,
        first_multicast: *const c_void,
        first_dns_server: *const c_void,
        dns_suffix: *const u16,
        description: *const u16,
        friendly_name: *const u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        kind: u32,
        oper_status: i32,
    }

    /// `SOCKET_ADDRESS`. A structure of its own here too: what follows it starts after its padding.
    #[repr(C)]
    struct SocketAddress {
        at: *const u8,
        length: i32,
    }

    /// The start of `IP_ADAPTER_UNICAST_ADDRESS_LH`.
    #[repr(C)]
    struct Unicast {
        length: u32,
        flags: u32,
        next: *const Unicast,
        address: SocketAddress,
        prefix_origin: i32,
        suffix_origin: i32,
        dad_state: i32,
    }

    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;
    /// No anycast, no multicast, no DNS servers.
    const ADDRESSES_ONLY: u32 = 0x2 | 0x4 | 0x8;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const ERROR_NO_DATA: u32 = 232;
    const IS_UP: i32 = 1;
    /// `IpDadStatePreferred`: checked to be nobody else's, and in use.
    const PREFERRED: i32 = 4;
    /// `IpSuffixOriginRandom`: a temporary IPv6 address, which another replaces within a day.
    const TEMPORARY: i32 = 5;

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetAdaptersAddresses(family: u32, flags: u32, reserved: *mut c_void, buffer: *mut Adapter, size: *mut u32) -> u32;
    }

    pub fn adapter_addresses() -> Result<Vec<AdapterAddress>, String> {
        // Of 8 bytes each, so that the structures in it are aligned.
        let mut buffer: Vec<u64> = vec![0; 2 * 1024];
        for _ in 0..4 {
            let mut size = (buffer.len() * 8) as u32;
            // SAFETY: the buffer is `size` bytes, which is what the call may write; it says when that is too little.
            let done = unsafe { GetAdaptersAddresses(0, ADDRESSES_ONLY, null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
            match done {
                0 => {
                    let kinds = marked::kinds();
                    // SAFETY: the call filled the buffer with a list whose pointers lead into the same buffer.
                    return Ok(unsafe { read(buffer.as_ptr().cast(), &kinds) });
                }
                ERROR_NO_DATA => return Ok(Vec::new()),
                ERROR_BUFFER_OVERFLOW => buffer = vec![0; size as usize / 8 + 512],
                e => return Err(format!("Windows did not list this PC's addresses: error {e}")),
            }
        }
        Err("Windows did not list this PC's addresses".into())
    }

    /// SAFETY: `first` leads a list that `GetAdaptersAddresses` wrote, still in memory.
    unsafe fn read(first: *const Adapter, kinds: &HashMap<String, NetworkKind>) -> Vec<AdapterAddress> {
        let mut found = Vec::new();
        let mut adapter = first;
        while let Some(a) = adapter.as_ref() {
            adapter = a.next;
            if a.oper_status != IS_UP || a.name.is_null() {
                continue;
            }
            let network = kinds.get(&CStr::from_ptr(a.name).to_string_lossy().to_uppercase());
            let network = network.copied().unwrap_or(NetworkKind::Other);
            let mut address = a.first_unicast;
            while let Some(u) = address.as_ref() {
                address = u.next;
                if u.dad_state != PREFERRED || u.suffix_origin == TEMPORARY {
                    continue;
                }
                if let Some(ip) = ip_of(u) {
                    found.push(AdapterAddress { ip, adapter: text(a.description), network });
                }
            }
        }
        found
    }

    /// SAFETY: `u.address` leads to a socket address of that length.
    unsafe fn ip_of(u: &Unicast) -> Option<IpAddr> {
        let length = usize::try_from(u.address.length).ok().filter(|n| *n >= 8 && !u.address.at.is_null())?;
        let bytes = std::slice::from_raw_parts(u.address.at, length);
        match u16::from_ne_bytes([bytes[0], bytes[1]]) {
            AF_INET => Some(Ipv4Addr::from(<[u8; 4]>::try_from(&bytes[4..8]).ok()?).into()),
            AF_INET6 => Some(Ipv6Addr::from(<[u8; 16]>::try_from(bytes.get(8..24)?).ok()?).into()),
            _ => None,
        }
    }

    /// SAFETY: `s` is null or a text that ends in 0.
    unsafe fn text(s: *const u16) -> String {
        if s.is_null() {
            return String::new();
        }
        let mut len = 0;
        while *s.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(s, len))
    }

    /// Windows' list of networks (`INetworkListManager`), which knows what each is marked as.
    mod marked {
        use super::{null_mut, HashMap, NetworkKind};
        use core::ffi::c_void;

        #[repr(C)]
        #[derive(Clone, Copy, Default)]
        struct Guid(u32, u16, u16, [u8; 8]);

        const fn of_the_list(first: u32) -> Guid {
            Guid(first, 0x570F, 0x4A9B, [0x8D, 0x69, 0x19, 0x9F, 0xDB, 0xA5, 0x72, 0x3B])
        }
        const NETWORK_LIST_MANAGER: Guid = of_the_list(0xDCB0_0C01);
        const I_NETWORK_LIST_MANAGER: Guid = of_the_list(0xDCB0_0000);
        const IN_ANY_PROGRAM: u32 = 0x17;

        // Places in each interface's table (netlistmgr.h). The first seven are the same in all of them.
        const RELEASE: usize = 2;
        const LIST_GET_CONNECTIONS: usize = 9;
        const ENUM_NEXT: usize = 8;
        const CONNECTION_GET_NETWORK: usize = 7;
        const CONNECTION_GET_ADAPTER_ID: usize = 12;
        const NETWORK_GET_CATEGORY: usize = 18;

        #[link(name = "ole32")]
        extern "system" {
            fn CoInitializeEx(reserved: *mut c_void, how: u32) -> i32;
            fn CoUninitialize();
            fn CoCreateInstance(class: *const Guid, outer: *mut c_void, context: u32, interface: *const Guid, out: *mut *mut c_void) -> i32;
        }

        /// One object of Windows', released when dropped. Never null, not even for the moment until it is dropped.
        struct Object(*mut c_void);

        impl Object {
            /// Calls the method at `place`, which takes one pointer to write its answer to.
            ///
            /// SAFETY: the interface has such a method there, and it writes a `T`.
            unsafe fn ask<T>(&self, place: usize, answer: &mut T) -> Option<()> {
                let method: unsafe extern "system" fn(*mut c_void, *mut T) -> i32 = std::mem::transmute(self.method(place));
                (method(self.0, answer) == 0).then_some(())
            }

            /// SAFETY: as [`Object::ask`], for a method that hands out another object.
            unsafe fn object(&self, place: usize) -> Option<Object> {
                let mut out: *mut c_void = null_mut();
                self.ask(place, &mut out)?;
                (!out.is_null()).then(|| Object(out))
            }

            /// SAFETY: the interface has a method at `place`.
            unsafe fn method(&self, place: usize) -> *const c_void {
                *(*self.0.cast::<*const *const c_void>()).add(place)
            }
        }

        impl Drop for Object {
            fn drop(&mut self) {
                // SAFETY: every such object has `Release` there, and this one is not used again.
                unsafe {
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(self.method(RELEASE));
                    release(self.0);
                }
            }
        }

        /// The kind of network behind each adapter, by the adapter's name (`{GUID}` in capitals). Empty when Windows
        /// does not tell.
        pub fn kinds() -> HashMap<String, NetworkKind> {
            // SAFETY: each call that begins well is ended once, after every object made in between is gone.
            unsafe {
                let begun = CoInitializeEx(null_mut(), 0) >= 0;
                let kinds = read().unwrap_or_default();
                if begun {
                    CoUninitialize();
                }
                kinds
            }
        }

        /// SAFETY: COM is in use on this thread.
        unsafe fn read() -> Option<HashMap<String, NetworkKind>> {
            let mut list: *mut c_void = null_mut();
            let made = CoCreateInstance(&NETWORK_LIST_MANAGER, null_mut(), IN_ANY_PROGRAM, &I_NETWORK_LIST_MANAGER, &mut list);
            if made != 0 || list.is_null() {
                return None;
            }
            let connections = Object(list).object(LIST_GET_CONNECTIONS)?;
            let mut kinds = HashMap::new();
            while let Some(connection) = next(&connections) {
                let mut adapter = Guid::default();
                if connection.ask(CONNECTION_GET_ADAPTER_ID, &mut adapter).is_none() {
                    continue;
                }
                let mut category = -1i32;
                let told = connection.object(CONNECTION_GET_NETWORK).and_then(|n| n.ask(NETWORK_GET_CATEGORY, &mut category));
                let kind = match (told, category) {
                    (Some(()), 0) => NetworkKind::Public,
                    (Some(()), 1) => NetworkKind::Private,
                    _ => NetworkKind::Other,
                };
                // An adapter on two networks is only as trusted as the other of them.
                let known = kinds.entry(name(&adapter)).or_insert(kind);
                if *known == NetworkKind::Private {
                    *known = kind;
                }
            }
            Some(kinds)
        }

        /// SAFETY: `list` is an `IEnumNetworkConnections`.
        unsafe fn next(list: &Object) -> Option<Object> {
            let method: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32 =
                std::mem::transmute(list.method(ENUM_NEXT));
            let (mut out, mut got) = (null_mut(), 0u32);
            let done = method(list.0, 1, &mut out, &mut got);
            (done == 0 && got == 1 && !out.is_null()).then(|| Object(out))
        }

        fn name(g: &Guid) -> String {
            let rest: String = g.3.iter().map(|b| format!("{b:02X}")).collect();
            format!("{{{:08X}-{:04X}-{:04X}-{}-{}}}", g.0, g.1, g.2, &rest[..4], &rest[4..])
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_pc_lists_its_own_addresses() {
        let all = adapter_addresses().unwrap();
        assert!(all.iter().any(|a| a.ip.is_loopback()), "{all:?}");
        assert!(all.iter().all(|a| !a.ip.is_loopback() || a.network == NetworkKind::Other), "this PC itself is no network");
    }

    /// Run by hand with `--ignored --nocapture`: what this PC says, and how long that takes.
    #[test]
    #[ignore]
    fn measured_the_addresses_of_this_pc() {
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let all = adapter_addresses().unwrap();
            println!("MEASURED {:?}: {} addresses", t.elapsed(), all.len());
        }
        for a in adapter_addresses().unwrap() {
            println!("ADDRESS {a:?}");
        }
    }
}
