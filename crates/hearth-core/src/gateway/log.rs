//! What each phone asked, kept in `hearth.db`: when, which phone, what and the number it was answered with. Never a text.

use super::store::{sql, Store};
use rusqlite::{params, Connection};

/// The newest entries kept.
pub const MAX_LOG: i64 = 5_000;
/// Of those, at most this many of callers that are no phone of the user's, so that strangers cannot push out the rest.
pub const MAX_STRANGERS_LOG: i64 = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRec {
    /// Unix seconds.
    pub at: i64,
    /// The phone's name; empty for a caller that was not paired.
    pub phone: String,
    pub asked: String,
    pub status: u16,
}

pub(super) fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gateway_log (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             at INTEGER NOT NULL,
             phone TEXT NOT NULL,
             asked TEXT NOT NULL,
             status INTEGER NOT NULL
         );",
    )
}

impl Store {
    pub fn write_log(&self, r: &LogRec) -> Result<(), String> {
        self.log_conn(|c| {
            sql(c.execute(
                "INSERT INTO gateway_log (at, phone, asked, status) VALUES (?1, ?2, ?3, ?4)",
                params![r.at, r.phone, r.asked, r.status],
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
            let mut stmt = sql(c.prepare("SELECT at, phone, asked, status FROM gateway_log ORDER BY id DESC LIMIT ?1"))?;
            let rows = sql(stmt.query_map(params![limit], |r| {
                Ok(LogRec { at: r.get(0)?, phone: r.get(1)?, asked: r.get(2)?, status: r.get(3)? })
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

    #[test]
    fn the_newest_entries_stay_and_strangers_take_only_their_part() {
        let tmp = TempDir::new().unwrap();
        let s = store(&paths(&tmp));
        let add = |phone: &str, at: i64| s.write_log(&LogRec { at, phone: phone.into(), asked: "/env".into(), status: 200 }).unwrap();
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
        assert_eq!((all[0].at, all[0].phone.as_str()), (MAX_LOG + 199, "phone"));
    }
}
