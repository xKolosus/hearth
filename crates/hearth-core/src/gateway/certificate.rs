//! The certificate the gateway shows, made on this PC and signed by nobody else. A phone knows it by its fingerprint,
//! which pairing gives it, so it notices any other machine that answers in this one's place.
//!
//! The certificate and its private key are one entry in the encrypted store ([`crate::key_vault`]). `hearth.db` keeps
//! only the fingerprint: it says that phones may already know a certificate. So one that is gone is an error, and a new
//! one is made only by [`renew_certificate`].

use super::sha256::sha256;
use super::status::Closed;
use crate::db::HearthDb;
use crate::key_store::SecretKey;
use crate::key_vault::{self, Vault};
use crate::paths::HearthPaths;
use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use rustls::crypto::aws_lc_rs::{default_provider, kx_group::X25519MLKEM768, sign::any_ecdsa_type};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::NoServerSessionStorage;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::ServerConfig;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where `schema_meta` keeps the fingerprint.
const KNOWN: &str = "gateway_certificate";
/// How long a certificate that phones know may read as missing before it counts as gone. While several programs use
/// Windows' store, an entry that is there can read as missing: for up to 5.6 s when it was measured (24 Dec 2026).
const PATIENCE: Duration = Duration::from_secs(8);

/// This PC's certificate, ready to use. The private key is only inside `tls`, which never shows it.
#[derive(Clone)]
pub struct Certificate {
    pub(super) tls: Arc<ServerConfig>,
    /// SHA-256 of the certificate, as 64 hex characters: what a phone is given when it is paired.
    pub fingerprint: String,
}

impl std::fmt::Debug for Certificate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Certificate").field("fingerprint", &self.fingerprint).finish_non_exhaustive()
    }
}

/// This PC's certificate, made now if it never had one. It can take [`PATIENCE`] to say that one is gone.
///
/// The store is read and a key is made while the database is free; its lock is held only to check once more and write.
pub(super) fn certificate_in(paths: &HearthPaths, vault: Option<&Vault>) -> Result<Certificate, Closed> {
    let vault = vault.ok_or(Closed::NoStore)?;
    let mut db = HearthDb::open(paths)?;
    let until = Instant::now() + PATIENCE;
    let mut differs_since = None;
    while Instant::now() < until {
        let known = known(&db.conn)?;
        let kept = vault.gateway_certificate().map_err(|e| format!("This PC's certificate cannot be read now: {e}."))?;
        let Some(kept) = kept else {
            if known.is_none() {
                let text = new_text()?;
                let made = read(&text)?;
                if remember_if_none(&mut db, &made, || vault.save_gateway_certificate(text.expose()))? {
                    return Ok(made);
                }
                // Another program was quicker: its certificate is read next.
                continue;
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        };
        let kept = read(&kept).map_err(Closed::CertificateDamaged)?;
        match known {
            Some(k) if k == kept.fingerprint => return Ok(kept),
            // One that is being replaced differs for a moment, until its fingerprint is written down too.
            Some(_) if differs_since.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Some(_) => return Err(Closed::CertificateNotKnown),
            None if remember_if_none(&mut db, &kept, || Ok(()))? => return Ok(kept),
            None => {}
        }
    }
    Err(Closed::CertificateGone)
}

/// Writes down that phones may know `certificate`, after `save`, unless one is written down already (false).
fn remember_if_none(db: &mut HearthDb, certificate: &Certificate, save: impl FnOnce() -> Result<(), String>) -> Result<bool, String> {
    change(db, |tx| {
        if known(tx)?.is_some() {
            return Ok(false);
        }
        save()?;
        remember(tx, &certificate.fingerprint)?;
        Ok(true)
    })
}

/// Makes a new certificate in the place of the one there is, and returns its fingerprint. Only for when the owner asks:
/// no phone accepts the new one before it is paired again, so every phone and open code is removed too. A gateway that
/// runs notices within seconds; [`super::renew`] tells it at once.
pub fn renew_certificate(paths: &HearthPaths) -> Result<String, String> {
    renew_certificate_in(paths, key_vault::vault())
}

pub(super) fn renew_certificate_in(paths: &HearthPaths, vault: Option<&Vault>) -> Result<String, String> {
    let vault = vault.ok_or(Closed::NoStore)?;
    let text = new_text()?;
    let made = read(&text)?;
    change(&mut HearthDb::open(paths)?, |tx| {
        tx.execute_batch("DELETE FROM gateway_tokens; DELETE FROM gateway_codes;").map_err(db_error)?;
        vault.save_gateway_certificate(text.expose())?;
        remember(tx, &made.fingerprint)
    })?;
    Ok(made.fingerprint)
}

fn db_error(e: rusqlite::Error) -> String {
    format!("gateway certificate: {e}")
}

/// One change at a time, also between programs: the gateway and `hearth pair` must not each keep a certificate.
fn change<T>(db: &mut HearthDb, f: impl FnOnce(&Transaction) -> Result<T, String>) -> Result<T, String> {
    let tx = db.conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(db_error)?;
    let done = f(&tx)?;
    tx.commit().map_err(db_error)?;
    Ok(done)
}

/// The fingerprint that phones may know.
pub(super) fn known(conn: &Connection) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM schema_meta WHERE key = ?1", params![KNOWN], |r| r.get(0)).optional().map_err(db_error)
}

fn remember(tx: &Transaction, fingerprint: &str) -> Result<(), String> {
    tx.execute(
        "INSERT INTO schema_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![KNOWN, fingerprint],
    )
    .map(|_| ())
    .map_err(db_error)
}

/// A new certificate and its private key as the encrypted store keeps them: both in hex, with a space between.
pub(super) fn new_text() -> Result<SecretKey, String> {
    let made = || -> Result<SecretKey, rcgen::Error> {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
        // Anyone who connects can read these names, so they do not name the PC. The dates are rcgen's, which never run
        // out: what counts is the fingerprint.
        let mut about = CertificateParams::new(vec!["hearth".to_string()])?;
        about.distinguished_name = DistinguishedName::new();
        about.distinguished_name.push(DnType::CommonName, "Hearth");
        let certificate = about.self_signed(&key)?;
        // At its full length from the start, so that no part of the key stays behind where the text grew.
        let mut text = String::with_capacity(4 * 1024);
        push_hex(&mut text, certificate.der());
        text.push(' ');
        push_hex(&mut text, key.serialized_der());
        Ok(SecretKey::new(text))
    };
    made().map_err(|e| format!("this PC's certificate could not be made: {e}"))
}

/// Refuses a certificate and a key that do not belong together.
pub(super) fn read(text: &SecretKey) -> Result<Certificate, String> {
    let (certificate, key) = text.expose().split_once(' ').ok_or("it is incomplete")?;
    let certificate = from_hex(certificate).ok_or("it is not in hex")?;
    let mut key = from_hex(key).ok_or("its key is not in hex")?;
    let fingerprint = to_hex(&sha256(&certificate));
    let tls = server_config(certificate, &key);
    wipe(&mut key);
    let tls = tls.map_err(|e| e.to_string())?;
    Ok(Certificate { tls: Arc::new(tls), fingerprint })
}

/// TLS 1.3 only, and only with the key exchange that also holds against a quantum computer: the one client is Hearth's
/// own app, which has it.
fn server_config(certificate: Vec<u8>, key: &[u8]) -> Result<ServerConfig, rustls::Error> {
    let key = any_ecdsa_type(&PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))?;
    let shown = CertifiedKey::new(vec![CertificateDer::from(certificate)], key);
    shown.keys_match()?;
    let provider = CryptoProvider { kx_groups: vec![X25519MLKEM768], ..default_provider() };
    let mut tls = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(shown)));
    // Each connection proves the key anew: no phone resumes one from before the certificate was replaced.
    tls.send_tls13_tickets = 0;
    tls.session_storage = Arc::new(NoServerSessionStorage {});
    Ok(tls)
}

/// Leaves nothing of a key in memory that is about to be free.
fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    std::hint::black_box(bytes);
}

fn push_hex(text: &mut String, bytes: &[u8]) {
    for b in bytes {
        for digit in [b >> 4, b & 15] {
            text.push(char::from_digit(digit.into(), 16).unwrap_or('0'));
        }
    }
}

fn to_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    push_hex(&mut text, bytes);
    text
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}
