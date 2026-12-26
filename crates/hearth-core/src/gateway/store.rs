//! Pairing codes, device tokens and each device's level, kept in `hearth.db` (schema v6 and v11) so serve's threads and
//! the CLI never race on a file. Codes and tokens are stored only as SHA-256 hashes, but for the start of a code; the
//! plain values exist once, in what the user is shown. Every function takes `now` (unix seconds) so expiry is testable.
//! A database error is an error, never "empty": callers refuse the request.

use super::sha256::sha256_hex;
use super::MAX_PAIR_FAILURES;
use crate::db::HearthDb;
use crate::os::{random_token, same_secret};
use crate::paths::HearthPaths;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::Mutex;

pub const CODE_TTL_SECS: i64 = 10 * 60;
pub const TOKEN_IDLE_SECS: i64 = 30 * 24 * 3600;
/// `last_used` is rewritten at most this often, so a busy client does not write on every request.
const TOUCH_EVERY_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRec {
    pub device: String,
    pub scope: String,
    pub level: Level,
    pub created: i64,
    pub last_used: i64,
}

/// What a phone may do. Only the PC changes it ([`Store::set_level`]); no request does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Reading only: how every phone starts.
    Watch,
    /// Answers, messages and stop too ([`super::acts`]).
    Full,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Watch => "watch",
            Level::Full => "full",
        }
    }

    /// Anything unknown is the lower one.
    fn parse(s: &str) -> Level {
        if s == "full" { Level::Full } else { Level::Watch }
    }
}

/// A phone that showed a valid token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// Its token's hash. A phone paired again under the same name has another one.
    pub key: String,
    pub device: String,
    pub level: Level,
}

pub(crate) fn migrate_v6(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gateway_codes (
             hash TEXT PRIMARY KEY,
             name TEXT NOT NULL,
             expires_at INTEGER NOT NULL,
             used_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS gateway_tokens (
             hash TEXT PRIMARY KEY,
             device TEXT NOT NULL UNIQUE,
             scope TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             last_used INTEGER NOT NULL
         );",
    )
    .map_err(|e| format!("sqlite migrate gateway: {e}"))
}

/// v11 (23 Dec 2026): a phone's level, the wrong tries on an open code, and the log of what phones asked. Additive.
pub(crate) fn migrate_v11(conn: &Connection) -> Result<(), String> {
    let add = |table: &str, column: &str, kind: &str| -> rusqlite::Result<()> {
        let mut has = conn.prepare("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?;
        if !has.exists(params![table, column])? {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
        Ok(())
    };
    add("gateway_tokens", "level", "TEXT NOT NULL DEFAULT 'watch'")
        .and_then(|_| add("gateway_codes", "head", "TEXT NOT NULL DEFAULT ''"))
        .and_then(|_| add("gateway_codes", "wrong", "INTEGER NOT NULL DEFAULT 0"))
        .and_then(|_| super::log::create(conn))
        .map_err(|e| format!("sqlite migrate gateway v11: {e}"))
}

pub struct Store {
    db: Mutex<HearthDb>,
    /// The log's own connection: a log entry that waits for a busy store must not hold up a phone's request.
    log: Mutex<HearthDb>,
}

/// The first characters of a code are kept as they are and only say which code is meant; the other 56 bits are secret.
const CODE_HEAD: usize = 6;

fn head_of(code: &str) -> &str {
    code.get(..CODE_HEAD).unwrap_or_default()
}

/// Control characters, invisible format characters (bidi overrides, zero-width, soft hyphen) and letters that look like
/// nothing: they can make a name read as something else.
pub(crate) fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c as u32, 0xAD | 0x61C | 0x115F | 0x1160 | 0x180E | 0x2800 | 0x3164 | 0xFFA0 | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xE0000..=0xE007F)
}

/// "Cosmin's Laptop" becomes "cosmin's-laptop"; empty is refused.
pub fn clean_device(raw: &str) -> Result<String, String> {
    let d: String = raw.split_whitespace().collect::<Vec<_>>().join("-").to_lowercase();
    let d: String = d.chars().filter(|c| !is_unsafe_char(*c) && !matches!(c, '\u{FE00}'..='\u{FE0F}')).take(40).collect();
    if d.is_empty() {
        return Err("the device name cannot be empty".into());
    }
    Ok(d)
}

pub(super) fn sql<T>(r: rusqlite::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("gateway store: {e}"))
}

impl Store {
    pub fn open(paths: &HearthPaths) -> Result<Store, String> {
        Ok(Store { db: Mutex::new(HearthDb::open(paths)?), log: Mutex::new(HearthDb::open(paths)?) })
    }

    fn conn<R>(&self, f: impl FnOnce(&Connection) -> Result<R, String>) -> Result<R, String> {
        let db = self.db.lock().map_err(|_| "gateway store is in a bad state".to_string())?;
        f(&db.conn)
    }

    /// The fingerprint of the certificate that phones may know.
    pub(super) fn known_certificate(&self) -> Result<Option<String>, String> {
        self.conn(super::certificate::known)
    }

    pub(super) fn log_conn<R>(&self, f: impl FnOnce(&Connection) -> Result<R, String>) -> Result<R, String> {
        let db = self.log.lock().map_err(|_| "gateway log is in a bad state".to_string())?;
        f(&db.conn)
    }

    /// A new one-time code for `device`, valid for [`CODE_TTL_SECS`]. `device` empty: the device that redeems the
    /// code names itself.
    pub fn create_code(&self, device: &str, now: i64) -> Result<String, String> {
        let device = if device.trim().is_empty() { String::new() } else { clean_device(device)? };
        let code = random_token()?[..20].to_string();
        self.conn(|c| {
            sql(c.execute("DELETE FROM gateway_codes WHERE expires_at <= ?1 OR used_at IS NOT NULL", params![now]))?;
            sql(c.execute(
                "INSERT INTO gateway_codes (hash, name, expires_at, used_at, head) VALUES (?1, ?2, ?3, NULL, ?4)",
                params![sha256_hex(&code), device, now + CODE_TTL_SECS, head_of(&code)],
            ))?;
            Ok(())
        })?;
        Ok(code)
    }

    /// Whether `code` starts like a code that is open now. Its head alone pairs nothing.
    pub fn resembles_an_open_code(&self, code: &str, now: i64) -> Result<bool, String> {
        self.conn(|c| {
            sql(c
                .query_row(
                    "SELECT 1 FROM gateway_codes WHERE head = ?1 AND head != '' AND used_at IS NULL AND expires_at > ?2",
                    params![head_of(code), now],
                    |_| Ok(()),
                )
                .optional())
            .map(|r| r.is_some())
        })
    }

    /// Counts a wrong try on the open code that `code` starts like, if there is one.
    fn count_wrong_try(&self, code: &str, now: i64) -> Result<(), String> {
        self.conn(|c| {
            sql(c.execute(
                "UPDATE gateway_codes SET wrong = wrong + 1
                 WHERE head = ?1 AND head != '' AND used_at IS NULL AND expires_at > ?2",
                params![head_of(code), now],
            ))
            .map(|_| ())
        })
    }

    /// Trades a code for a token. `Ok(None)`: unknown, used, expired, or tried wrong too often; such a try is counted.
    pub fn redeem(&self, code: &str, client_name: &str, now: i64) -> Result<Option<(String, String)>, String> {
        let done = self.trade(code, client_name, now)?;
        if done.is_none() {
            self.count_wrong_try(code, now)?;
        }
        Ok(done)
    }

    /// One transaction. Returns the device name and the plain token. A name that already belongs to another device gets a
    /// suffix (`laptop-2`): redeeming never replaces someone else's token.
    fn trade(&self, code: &str, client_name: &str, now: i64) -> Result<Option<(String, String)>, String> {
        let hash = sha256_hex(code);
        let token = random_token()?;
        self.conn(|c| {
            sql(c.execute_batch("BEGIN IMMEDIATE"))?;
            let done = (|| -> Result<Option<(String, String)>, String> {
                let n = sql(c.execute(
                    "UPDATE gateway_codes SET used_at = ?1
                     WHERE hash = ?2 AND used_at IS NULL AND expires_at > ?1 AND wrong < ?3",
                    params![now, hash, MAX_PAIR_FAILURES as i64],
                ))?;
                if n != 1 {
                    return Ok(None);
                }
                let mut name: String =
                    sql(c.query_row("SELECT name FROM gateway_codes WHERE hash = ?1", params![hash], |r| r.get(0)))?;
                if name.is_empty() {
                    name = clean_device(client_name).unwrap_or_else(|_| "new-device".into());
                }
                let taken = |n: &str| -> Result<bool, String> {
                    sql(c.query_row("SELECT COUNT(*) FROM gateway_tokens WHERE device = ?1", params![n], |r| r.get::<_, i64>(0)))
                        .map(|k| k > 0)
                };
                let base = name.clone();
                let mut k = 1;
                while taken(&name)? {
                    k += 1;
                    let suffix = format!("-{k}");
                    name = format!("{}{suffix}", base.chars().take(40 - suffix.len()).collect::<String>());
                }
                sql(c.execute(
                    "INSERT INTO gateway_tokens (hash, device, scope, created_at, last_used) VALUES (?1, ?2, 'read', ?3, ?3)",
                    params![sha256_hex(&token), name, now],
                ))?;
                Ok(Some((name, token.clone())))
            })();
            // Anything but a clean success rolls back, a failed COMMIT included.
            let committed = matches!(done, Ok(Some(_))) && c.execute_batch("COMMIT").is_ok();
            if !committed {
                let _ = c.execute_batch("ROLLBACK");
                return match done {
                    Err(e) => Err(e),
                    Ok(None) => Ok(None),
                    Ok(Some(_)) => Err("gateway store: commit failed".to_string()),
                };
            }
            done
        })
    }

    /// The live device with scope `read` that `token` belongs to. At most one row is updated (its `last_used`).
    pub fn caller(&self, token: &str, now: i64) -> Result<Option<Caller>, String> {
        let hash = sha256_hex(token);
        self.conn(|c| {
            let row: Option<(String, String, i64, String, String)> = sql(c
                .query_row(
                    "SELECT hash, scope, last_used, device, level FROM gateway_tokens WHERE hash = ?1 AND last_used > ?2",
                    params![hash, now - TOKEN_IDLE_SECS],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional())?;
            let Some((stored, scope, last_used, device, level)) = row else { return Ok(None) };
            if !same_secret(&stored, &hash) || scope != "read" {
                return Ok(None);
            }
            if now - last_used >= TOUCH_EVERY_SECS {
                // Guarded by the hash: a token revoked in between simply matches nothing.
                sql(c.execute("UPDATE gateway_tokens SET last_used = ?1 WHERE hash = ?2", params![now, hash]))?;
            }
            Ok(Some(Caller { key: hash, device, level: Level::parse(&level) }))
        })
    }

    pub fn authorize(&self, token: &str, now: i64) -> Result<bool, String> {
        Ok(self.caller(token, now)?.is_some())
    }

    /// Whether the phone with this [`Caller::key`] was not removed since. It does not look at `last_used`: it is only asked
    /// during a wait of 25 s, and [`Store::caller`] checked that when the request came.
    pub fn is_paired(&self, key: &str) -> Result<bool, String> {
        self.conn(|c| {
            sql(c.query_row("SELECT 1 FROM gateway_tokens WHERE hash = ?1", params![key], |_| Ok(())).optional()).map(|r| r.is_some())
        })
    }

    /// Live devices. Prunes idle tokens and spent or expired codes.
    pub fn list(&self, now: i64) -> Result<Vec<TokenRec>, String> {
        self.conn(|c| {
            sql(c.execute("DELETE FROM gateway_tokens WHERE last_used <= ?1", params![now - TOKEN_IDLE_SECS]))?;
            sql(c.execute("DELETE FROM gateway_codes WHERE expires_at <= ?1 OR used_at IS NOT NULL", params![now]))?;
            let mut stmt =
                sql(c.prepare("SELECT device, scope, created_at, last_used, level FROM gateway_tokens ORDER BY device"))?;
            let rows = sql(stmt.query_map([], |r| {
                let level = Level::parse(&r.get::<_, String>(4)?);
                Ok(TokenRec { device: r.get(0)?, scope: r.get(1)?, level, created: r.get(2)?, last_used: r.get(3)? })
            }))?;
            rows.map(|r| sql(r)).collect()
        })
    }

    /// Gives a paired device another level, from its next request on. False when there is no such device.
    pub fn set_level(&self, device: &str, level: Level) -> Result<bool, String> {
        let device = clean_device(device)?;
        self.conn(|c| {
            let n = sql(c.execute("UPDATE gateway_tokens SET level = ?1 WHERE device = ?2", params![level.as_str(), device]))?;
            Ok(n > 0)
        })
    }

    /// Drops a device's token and its pending codes. Requests of its that wait end within a quarter of a second. False when there was no token.
    pub fn revoke(&self, device: &str) -> Result<bool, String> {
        let device = clean_device(device)?;
        self.conn(|c| {
            sql(c.execute("DELETE FROM gateway_codes WHERE name = ?1 AND used_at IS NULL", params![device]))?;
            Ok(sql(c.execute("DELETE FROM gateway_tokens WHERE device = ?1", params![device]))? > 0)
        })
    }
}
