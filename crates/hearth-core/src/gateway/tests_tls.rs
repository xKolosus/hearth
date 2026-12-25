//! The gateway inside TLS, over 127.0.0.1, read by a made-up phone that knows the certificate by its fingerprint.

use super::certificate::{certificate_in, new_text, read, Certificate};
use super::doors::start;
use super::switch::offer;
use super::tests::{now, paths, raw, store, Fake};
use super::*;
use crate::key_vault::Vault;
use crate::paths::HearthPaths;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::crypto::{verify_tls13_signature, CryptoProvider, SupportedKxGroup};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    AlertDescription, CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error, NamedGroup, ProtocolVersion,
    SignatureScheme, StreamOwned, SupportedProtocolVersion,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// The phone's check: this one certificate, and that the other side holds its key.
#[derive(Debug)]
struct Pin(String);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        shown: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let fingerprint: String = sha256(shown).iter().map(|b| format!("{b:02x}")).collect();
        if fingerprint == self.0 {
            return Ok(ServerCertVerified::assertion());
        }
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 only".into()))
    }

    fn verify_tls13_signature(&self, said: &[u8], by: &CertificateDer<'_>, signed: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(said, by, signed, &default_provider().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider().signature_verification_algorithms.supported_schemes()
    }
}

pub(super) type Phone = StreamOwned<ClientConnection, TcpStream>;

/// Connects as a phone would, with these TLS versions and, if given, only these key exchanges.
fn connect_with(
    addr: SocketAddr,
    fingerprint: &str,
    versions: &[&'static SupportedProtocolVersion],
    groups: Option<Vec<&'static dyn SupportedKxGroup>>,
) -> std::io::Result<Phone> {
    let mut provider = default_provider();
    if let Some(groups) = groups {
        provider = CryptoProvider { kx_groups: groups, ..provider };
    }
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(versions)
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin(fingerprint.to_string())))
        .with_no_client_auth();
    let mut conn = ClientConnection::new(Arc::new(config), ServerName::try_from("hearth").unwrap()).unwrap();
    let mut tcp = TcpStream::connect(addr)?;
    tcp.set_read_timeout(Some(Duration::from_secs(35)))?;
    while conn.is_handshaking() {
        conn.complete_io(&mut tcp)?;
    }
    Ok(StreamOwned::new(conn, tcp))
}

pub(super) fn connect(addr: SocketAddr, fingerprint: &str) -> std::io::Result<Phone> {
    connect_with(addr, fingerprint, &[&rustls::version::TLS13], None)
}

/// Sends one request and reads to the end of the answer, which must be a proper end. Status 0: no answer.
pub(super) fn ask(phone: &mut Phone, request: &str) -> (u16, Value) {
    let _ = phone.write_all(request.as_bytes()).and_then(|_| phone.flush());
    let mut out = Vec::new();
    if phone.read_to_end(&mut out).is_err() {
        return (0, Value::Null);
    }
    let text = String::from_utf8(out).unwrap();
    let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(Value::Null))
}

pub(super) fn get(addr: SocketAddr, fingerprint: &str, path: &str, token: &str) -> (u16, Value) {
    ask(&mut connect(addr, fingerprint).unwrap(), &format!("GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n"))
}

fn post_pair(addr: SocketAddr, fingerprint: &str, code: &str) -> (u16, Value) {
    let body = json!({"code": code, "name": "phone"}).to_string();
    let request = format!("POST /pair HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    ask(&mut connect(addr, fingerprint).unwrap(), &request)
}

pub(super) fn paired(addr: SocketAddr, fingerprint: &str, p: &HearthPaths) -> String {
    let code = store(p).create_code("phone", now()).unwrap();
    let (status, v) = post_pair(addr, fingerprint, &code);
    assert_eq!(status, 200, "{v}");
    v["token"].as_str().unwrap().to_string()
}

pub(super) fn a_certificate() -> Certificate {
    read(&new_text().unwrap()).unwrap()
}

/// A gateway inside TLS with a certificate of its own, which no store keeps.
fn up(tmp: &TempDir) -> (SocketAddr, String, HearthPaths) {
    let (p, c) = (paths(tmp), a_certificate());
    let addr = start("127.0.0.1:0".parse().unwrap(), Gateway::new(store(&p), Arc::new(Fake)), Some(&c)).unwrap();
    (addr, c.fingerprint, p)
}

/// A gateway inside TLS with the certificate that `vault` keeps.
fn up_with(p: &HearthPaths, vault: Option<&Vault>) -> Result<SocketAddr, String> {
    let c = certificate_in(p, vault)?;
    start("127.0.0.1:0".parse().unwrap(), Gateway::new(store(p), Arc::new(Fake)), Some(&c))
}

/// What pairing gives a phone.
fn offered(p: &HearthPaths, cfg: &GatewayConfig, vault: Option<&Vault>) -> Result<PairOffer, String> {
    offer(p, cfg, vec![cfg.listen_addr()], "phone", vault)
}

/// What TLS itself says went wrong.
fn tls_error(e: &std::io::Error) -> &Error {
    e.get_ref().and_then(|e| e.downcast_ref()).unwrap_or_else(|| panic!("not a TLS error: {e:?}"))
}

/// How long the gateway keeps a connection on which `drip` is sent, then a zero every 300 ms.
fn kept_open(addr: SocketAddr, drip: &[u8]) -> Duration {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
    let t = Instant::now();
    s.write_all(drip).unwrap();
    while t.elapsed() < Duration::from_secs(12) {
        match s.read(&mut [0u8; 64]) {
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            _ => break,
        }
        if !drip.is_empty() && s.write_all(&[0]).is_err() {
            break;
        }
    }
    t.elapsed()
}

#[test]
fn a_phone_pairs_and_reads_with_the_quantum_safe_key_exchange() {
    let tmp = TempDir::new().unwrap();
    let (addr, pin, p) = up(&tmp);
    let token = paired(addr, &pin, &p);
    assert_eq!(get(addr, &pin, "/env", &token), (200, json!({"name": "test-box"})));
    assert_eq!(get(addr, &pin, "/env", "not-a-token").0, 401);
    let phone = connect(addr, &pin).unwrap();
    assert_eq!(phone.conn.negotiated_key_exchange_group().unwrap().name(), NamedGroup::X25519MLKEM768);
    assert_eq!(phone.conn.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    // Whoever cannot do it gets no weaker one.
    let old = connect_with(addr, &pin, &[&rustls::version::TLS13], Some(vec![kx_group::X25519, kx_group::SECP256R1])).unwrap_err();
    assert_eq!(tls_error(&old), &Error::AlertReceived(AlertDescription::HandshakeFailure));
}

#[test]
fn a_phone_refuses_a_machine_with_another_certificate() {
    let (tmp, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let ((_, pin, _), (impostor, its_own, _)) = (up(&tmp), up(&other));
    assert_ne!(pin, its_own);
    let refused = connect(impostor, &pin).unwrap_err();
    assert_eq!(tls_error(&refused), &CertificateError::ApplicationVerificationFailure.into());
    assert!(connect(impostor, &its_own).is_ok());
}

#[test]
fn an_older_tls_and_plain_http_get_no_answer() {
    let tmp = TempDir::new().unwrap();
    let (addr, pin, p) = up(&tmp);
    let old = connect_with(addr, &pin, &[&rustls::version::TLS12], None).unwrap_err();
    assert_eq!(tls_error(&old), &Error::AlertReceived(AlertDescription::ProtocolVersion));
    let token = paired(addr, &pin, &p);
    let request = format!("GET /env HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n\r\n");
    assert_eq!(raw(addr, request.as_bytes()), (0, Value::Null));
    let mut plain = TcpStream::connect(addr).unwrap();
    plain.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut said = Vec::new();
    let _ = plain.write_all(request.as_bytes()).and_then(|_| plain.read_to_end(&mut said).map(|_| ()));
    assert!(said.len() <= 7, "a TLS alert at most: {said:?}");
    assert_eq!(get(addr, &pin, "/env", &token).0, 200);
}

#[test]
fn a_handshake_that_does_not_end_is_dropped_and_keeps_no_phone_out() {
    let tmp = TempDir::new().unwrap();
    let (addr, pin, p) = up(&tmp);
    let token = paired(addr, &pin, &p);
    // The start of a real handshake that says 512 bytes follow.
    let hello: &[u8] = b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03";
    let _crowd: Vec<TcpStream> = (0..80).map(|_| TcpStream::connect(addr).unwrap()).collect();
    let t = Instant::now();
    assert!((0..10).all(|_| get(addr, &pin, "/env", &token).0 == 200));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    std::thread::scope(|scope| {
        let kept: Vec<_> = [b"".as_slice(), hello].map(|drip| scope.spawn(move || kept_open(addr, drip))).into_iter().collect();
        for k in kept {
            let k = k.join().unwrap();
            assert!(k > Duration::from_secs(3) && k < Duration::from_secs(8), "{k:?}");
        }
    });
}

#[test]
fn the_limits_on_requests_and_codes_hold_inside_tls() {
    let tmp = TempDir::new().unwrap();
    let (addr, pin, p) = up(&tmp);
    let big = format!("GET /env HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(MAX_REQUEST + 100));
    // A reset can eat the answer on Windows (status 0); either way it is refused.
    assert!(matches!(ask(&mut connect(addr, &pin).unwrap(), &big).0, 431 | 0));
    let long = format!("POST /pair HTTP/1.1\r\nContent-Length: {}\r\n\r\n", MAX_REQUEST * 2);
    assert!(matches!(ask(&mut connect(addr, &pin).unwrap(), &long).0, 413 | 0));
    let code = store(&p).create_code("phone", now()).unwrap();
    let wrong = format!("{}{}", &code[..19], if code.ends_with('0') { "1" } else { "0" });
    for _ in 0..MAX_PAIR_FAILURES {
        assert_eq!(post_pair(addr, &pin, &wrong).0, 403);
    }
    assert_eq!(post_pair(addr, &pin, &code).0, 403, "guessed at too often: it is over");
    // A request that never ends, after a handshake that did.
    let mut slow = connect(addr, &pin).unwrap();
    let t = Instant::now();
    assert_eq!(ask(&mut slow, "GET /env HTTP/1.1\r\n").0, 0);
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
}

#[test]
fn without_an_encrypted_store_nothing_listens_and_nothing_is_paired() {
    let tmp = TempDir::new().unwrap();
    let p = paths(&tmp);
    let cfg = GatewayConfig { enabled: true, port: 0, bind: None, tls: true };
    for refused in [
        up_with(&p, None).unwrap_err(),
        offered(&p, &cfg, None).unwrap_err(),
        renew_certificate(&p).unwrap_err(),
    ] {
        assert!(refused.contains("encrypted store"), "{refused}");
    }
}

/// With the real encrypted store of Windows, under a name of the test's own.
#[cfg(windows)]
pub(super) mod kept {
    use super::super::certificate::renew_certificate_in;
    use super::*;

    /// Leaves nothing in the store, however the test ends.
    pub(in super::super) struct OwnVault(pub Vault);

    impl OwnVault {
        pub fn new(name: &str) -> OwnVault {
            OwnVault(Vault::for_test(name))
        }
    }

    impl Drop for OwnVault {
        fn drop(&mut self) {
            // An entry can read as missing for a moment, and would then stay.
            for _ in 0..3 {
                let _ = self.0.clear();
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    fn on() -> GatewayConfig {
        GatewayConfig { enabled: true, port: 0, bind: None, tls: true }
    }

    /// What the store keeps, once it shows it.
    fn text_in(vault: &OwnVault) -> crate::key_store::SecretKey {
        let t = Instant::now();
        loop {
            match vault.0.gateway_certificate().unwrap() {
                Some(text) => return text,
                None => assert!(t.elapsed() < Duration::from_secs(8), "nothing is kept"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn files_in(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let entries = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        entries.flat_map(|e| if e.is_dir() { files_in(&e) } else { vec![e] }).collect()
    }

    #[test]
    fn the_certificate_outlives_a_restart_and_is_what_pairing_gives() {
        let (tmp, vault) = (TempDir::new().unwrap(), OwnVault::new("gateway-restart"));
        let p = paths(&tmp);
        let offer = offered(&p, &on(), Some(&vault.0)).unwrap();
        let pin = offer.fingerprint.unwrap();
        assert!(pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit()), "{pin}");
        let up = || up_with(&p, Some(&vault.0)).unwrap();
        let (status, v) = post_pair(up(), &pin, &offer.code);
        assert_eq!(status, 200, "{v}");
        // Another start of the gateway: the phone needs nothing new.
        assert_eq!(get(up(), &pin, "/env", v["token"].as_str().unwrap()).0, 200);
        let plain = GatewayConfig { tls: false, ..on() };
        assert_eq!(offered(&p, &plain, Some(&vault.0)).unwrap().fingerprint, None);
    }

    #[test]
    fn two_that_ask_first_at_once_get_the_same_certificate() {
        let (tmp, vault) = (TempDir::new().unwrap(), OwnVault::new("gateway-race"));
        let p = paths(&tmp);
        drop(store(&p));
        let made: Vec<String> = std::thread::scope(|scope| {
            let asks: Vec<_> = (0..4).map(|_| scope.spawn(|| certificate_in(&p, Some(&vault.0)).unwrap().fingerprint)).collect();
            asks.into_iter().map(|a| a.join().unwrap()).collect()
        });
        assert!(made.iter().all(|f| *f == made[0]), "{made:?}");
    }

    #[test]
    fn the_private_key_is_in_no_file_and_in_no_message() {
        let (tmp, vault) = (TempDir::new().unwrap(), OwnVault::new("gateway-key"));
        let p = paths(&tmp);
        let made = certificate_in(&p, Some(&vault.0)).unwrap();
        let text = text_in(&vault);
        let key_hex = text.expose().split_once(' ').unwrap().1;
        let key: Vec<u8> = (0..key_hex.len()).step_by(2).map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16).unwrap()).collect();
        // The secret number itself, which every way to write a P-256 key holds: it follows this mark in PKCS #8.
        let mark = [0x02, 0x01, 0x01, 0x04, 0x20];
        let at = key.windows(5).position(|w| w == mark).unwrap() + 5;
        let secret = &key[at..at + 32];
        let secret_hex: String = secret.iter().map(|b| format!("{b:02x}")).collect();
        let files = files_in(&p.hearth_state_dir);
        assert!(!files.is_empty());
        let mut knows_the_certificate = false;
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            let has = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
            assert!(!has(secret) && !has(secret_hex.as_bytes()) && !has(b"PRIVATE KEY"), "{}", f.display());
            knows_the_certificate |= has(made.fingerprint.as_bytes());
        }
        assert!(knows_the_certificate, "the files were looked at while they held the certificate's fingerprint");
        let shown = format!("{made:?} {:?} {text:?}", made.tls);
        assert!(!shown.contains(&secret_hex) && !shown.contains(&format!("{secret:?}")), "{shown}");
    }

    #[test]
    fn a_lost_or_damaged_certificate_is_replaced_only_when_asked() {
        let (tmp, vault) = (TempDir::new().unwrap(), OwnVault::new("gateway-lost"));
        let p = paths(&tmp);
        let first = certificate_in(&p, Some(&vault.0)).unwrap().fingerprint;
        let good = text_in(&vault);
        let other = new_text().unwrap();
        let mixed = format!("{} {}", good.expose().split_once(' ').unwrap().0, other.expose().split_once(' ').unwrap().1);
        let empty = OwnVault::new("gateway-empty");
        let refused_with = |vault: &OwnVault, why: &str| {
            let e = up_with(&p, Some(&vault.0)).unwrap_err();
            assert!(e.contains(why) && e.contains("pair every phone again"), "{e}");
        };
        let refused = |why: &str| refused_with(&vault, why);
        refused_with(&empty, "gone");
        assert!(empty.0.gateway_certificate().unwrap().is_none(), "none was made");
        for damaged in ["no certificate", "00 é", "zz zz", "00 00", &mixed] {
            vault.0.save_gateway_certificate(damaged).unwrap();
            refused("damaged");
        }
        vault.0.save_gateway_certificate(other.expose()).unwrap();
        refused("not the one its phones know");
        // The right one again, and all is as it was.
        vault.0.save_gateway_certificate(good.expose()).unwrap();
        assert_eq!(certificate_in(&p, Some(&vault.0)).unwrap().fingerprint, first);
        // One that reads as missing only for a moment is no lost one.
        std::thread::scope(|scope| {
            let look = scope.spawn(|| certificate_in(&p, Some(&empty.0)).unwrap().fingerprint);
            std::thread::sleep(Duration::from_millis(600));
            assert!(!look.is_finished());
            empty.0.save_gateway_certificate(good.expose()).unwrap();
            assert_eq!(look.join().unwrap(), first);
        });
    }

    #[test]
    fn a_new_certificate_makes_every_phone_pair_again() {
        let (tmp, vault) = (TempDir::new().unwrap(), OwnVault::new("gateway-renew"));
        let p = paths(&tmp);
        let up = || up_with(&p, Some(&vault.0)).unwrap();
        let old_pin = certificate_in(&p, Some(&vault.0)).unwrap().fingerprint;
        let token = paired(up(), &old_pin, &p);
        let open_code = store(&p).create_code("tablet", now()).unwrap();
        let new_pin = renew_certificate_in(&p, Some(&vault.0)).unwrap();
        assert_ne!(new_pin, old_pin);
        let addr = up();
        assert!(connect(addr, &old_pin).is_err());
        assert_eq!(get(addr, &new_pin, "/env", &token).0, 401);
        assert_eq!(post_pair(addr, &new_pin, &open_code).0, 403);
        assert!(store(&p).list(now()).unwrap().is_empty());
        let again = paired(addr, &new_pin, &p);
        assert_eq!(get(addr, &new_pin, "/env", &again).0, 200);
    }
}
