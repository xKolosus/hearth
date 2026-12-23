//! What each phone asked, kept in `hearth.db`: when, which phone, what and the number it was answered with. Never a text.

use super::store::{sql, Store};
use rusqlite::{params, Connection};

/// The newest entries kept.
pub const MAX_LOG: i64 = 5_000;
/// Of those, at most this many of callers that are no phone of the user's, so that strangers cannot push out the rest.
pub const MAX_STRANGERS_LOG: i64 = 500;
const SAME_WITHIN_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRec {
    /// Unix seconds.
    pub at: i64,
    /// The phone's name; empty for a caller that was not paired.
    pub phone: String,
    pub asked: String,
    pub status: u16,
    /// How often it asked the same and got the same in the minute from `at` on.
    pub times: u32,
}

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gateway_log (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             at INTEGER NOT NULL,
             phone TEXT NOT NULL,
             asked TEXT NOT NULL,
             status INTEGER NOT NULL,
             times INTEGER NOT NULL DEFAULT 1
         );
         CREATE INDEX IF NOT EXISTS idx_gateway_log_same ON gateway_log(phone, asked, status, id);",
    )
}

impl Store {
    /// Adds an entry, or counts it with the same one of the last minute: a phone that asks without end fills no log.
    pub fn write_log(&self, r: &LogRec) -> Result<(), String> {
        self.log_conn(|c| {
            let same = sql(c.execute(
                "UPDATE gateway_log SET times = times + ?5 WHERE at > ?1 - ?6 AND id =
                   (SELECT id FROM gateway_log WHERE phone = ?2 AND asked = ?3 AND status = ?4 ORDER BY id DESC LIMIT 1)",
                params![r.at, r.phone, r.asked, r.status, r.times, SAME_WITHIN_SECS],
            ))?;
            if same > 0 {
                return Ok(());
            }
            sql(c.execute(
                "INSERT INTO gateway_log (at, phone, asked, status, times) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![r.at, r.phone, r.asked, r.status, r.times],
            ))?;
            if r.phone.is_empty() {
                sql(c.execute(
                    "DELETE FROM gateway_log WHERE phone = '' AND id <=
                       (SELECT id FROM gateway_log WHERE phone = '' ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                    params![MAX_STRANGERS_LOG],
                ))?;
            }
            sql(c.execute(
                "DELETE FROM gateway_log WHERE id <= (SELECT id FROM gateway_log ORDER BY id DESC LIMIT 1 OFFSET ?1)",
                params![MAX_LOG],
            ))?;
            Ok(())
        })
    }

    /// The newest entries first.
    pub fn read_log(&self, limit: u32) -> Result<Vec<LogRec>, String> {
        self.log_conn(|c| {
            let mut stmt = sql(c.prepare("SELECT at, phone, asked, status, times FROM gateway_log ORDER BY id DESC LIMIT ?1"))?;
            let rows = sql(stmt.query_map(params![limit], |r| {
                Ok(LogRec { at: r.get(0)?, phone: r.get(1)?, asked: r.get(2)?, status: r.get(3)?, times: r.get(4)? })
            }))?;
            rows.map(sql).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{paths, store};
    use super::*;
    use tempfile::TempDir;

    fn entry(phone: &str, at: i64, asked: &str) -> LogRec {
        LogRec { at, phone: phone.into(), asked: asked.into(), status: 200, times: 1 }
    }

    #[test]
    fn the_same_request_within_a_minute_is_one_entry_with_a_number() {
        let tmp = TempDir::new().unwrap();
        let s = store(&paths(&tmp));
        s.write_log(&entry("other", 900, "/env")).unwrap();
        for at in 1_000..1_060 {
            s.write_log(&entry("phone", at, "/env")).unwrap();
            s.write_log(&entry("phone", at, "/anvil")).unwrap();
        }
        s.write_log(&LogRec { status: 503, ..entry("phone", 1_010, "/env") }).unwrap();
        s.write_log(&entry("phone", 1_060, "/env")).unwrap();
        let seen: Vec<_> = s.read_log(10).unwrap().into_iter().map(|r| (r.phone, r.asked, r.status, r.at, r.times)).collect();
        let of = |phone: &str, asked: &str, status: u16, at: i64, times: u32| (phone.to_string(), asked.to_string(), status, at, times);
        assert_eq!(
            seen,
            [
                of("phone", "/env", 200, 1_060, 1),
                of("phone", "/env", 503, 1_010, 1),
                of("phone", "/anvil", 200, 1_000, 60),
                of("phone", "/env", 200, 1_000, 60),
                of("other", "/env", 200, 900, 1),
            ]
        );
    }

    #[test]
    fn the_newest_entries_stay_and_strangers_take_only_their_part() {
        let tmp = TempDir::new().unwrap();
        let s = store(&paths(&tmp));
        // Two minutes apart, so that none is counted with the one before.
        let add = |phone: &str, n: i64| s.write_log(&entry(phone, n * 120, "/env")).unwrap();
        // One transaction, or five thousand commits would make this test slow.
        s.log_conn(|c| sql(c.execute_batch("BEGIN"))).unwrap();
        for at in 0..MAX_LOG {
            add("phone", at);
        }
        for at in 0..MAX_STRANGERS_LOG + 100 {
            add("", at);
        }
        s.log_conn(|c| sql(c.execute_batch("COMMIT"))).unwrap();
        let all = s.read_log(10_000).unwrap();
        let strangers = all.iter().filter(|r| r.phone.is_empty()).count() as i64;
        assert_eq!((all.len() as i64, strangers), (MAX_LOG, MAX_STRANGERS_LOG));
        for at in 0..200 {
            add("phone", MAX_LOG + at);
        }
        let all = s.read_log(10_000).unwrap();
        assert_eq!(all.len() as i64, MAX_LOG);
        assert_eq!((all[0].at, all[0].phone.as_str()), ((MAX_LOG + 199) * 120, "phone"));
    }
}
