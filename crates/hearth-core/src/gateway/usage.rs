//! What is left of each plan, from the readings Hearth already saved. It asks no provider and starts no program.

use crate::db::HearthDb;
use crate::ledger::Ledger;
use crate::model::{Provider, QuotaBucket};
use crate::paths::HearthPaths;
use crate::quota_policy::{is_estimated_bucket, window_name};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

/// A saved reading, and when its number last changed (unknown for one from the older cache file).
type Reading = (QuotaBucket, Option<DateTime<Utc>>);

pub fn saved(db: &HearthDb, paths: &HearthPaths) -> Vec<Reading> {
    let stored = stored(db).unwrap_or_default();
    if !stored.is_empty() {
        return stored;
    }
    Ledger::new(paths.clone()).read_cached_quota().into_iter().map(|b| (b, None)).collect()
}

fn stored(db: &HearthDb) -> rusqlite::Result<Vec<Reading>> {
    let mut stmt = db.conn.prepare(
        "SELECT provider, bucket_id, group_name, name, window, remaining_fraction, reset_time, description, captured_at
         FROM quota_snapshots ORDER BY provider, bucket_id",
    )?;
    let time = |s: Option<String>| s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok()).map(|t| t.with_timezone(&Utc));
    let rows = stmt.query_map([], |r| {
        let Some(provider) = Provider::from_db_text(&r.get::<_, String>(0)?) else { return Ok(None) };
        let bucket = QuotaBucket {
            provider,
            id: r.get(1)?,
            group: r.get(2)?,
            name: r.get(3)?,
            window: r.get(4)?,
            remaining_fraction: r.get(5)?,
            reset_time: time(r.get(6)?),
            description: r.get(7)?,
        };
        Ok(Some((bucket, time(r.get(8)?))))
    })?;
    Ok(rows.flatten().flatten().collect())
}

/// Each provider with its windows. `over`: the window started anew since the reading, so its number no longer holds.
pub fn plans(readings: Vec<Reading>, now: DateTime<Utc>) -> Value {
    let mut plans: Vec<Value> = Vec::new();
    for (b, changed) in readings {
        let window = json!({
            "group": b.group,
            "window": window_name(&b),
            "left_percent": (b.remaining_fraction.clamp(0.0, 1.0) * 100.0).round() as u32,
            "resets_at": b.reset_time.map(|t| t.to_rfc3339()),
            "changed_at": changed.map(|t| t.to_rfc3339()),
            "estimate": is_estimated_bucket(&b),
            "over": b.reset_time.is_some_and(|t| t <= now),
        });
        let id = b.provider.db_text();
        match plans.iter_mut().find(|p| p["provider"] == id).and_then(|p| p["windows"].as_array_mut()) {
            Some(windows) => windows.push(window),
            None => plans.push(json!({"provider": id, "name": b.provider.display_name(), "windows": [window]})),
        }
    }
    json!({ "plans": plans })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn the_saved_readings_are_shown_by_plan_and_an_old_window_says_so() {
        let tmp = TempDir::new().unwrap();
        let paths = super::super::tests::paths(&tmp);
        let db = HearthDb::open(&paths).unwrap();
        assert_eq!(plans(saved(&db, &paths), Utc::now()), json!({"plans": []}));
        let add = |provider: &str, id: &str, window: &str, left: f64, reset: &str| {
            db.conn
                .execute(
                    "INSERT INTO quota_snapshots VALUES (?1, ?2, 'All models', 'x', ?3, ?4, ?5, NULL, '2026-12-23T10:00:00+00:00')",
                    rusqlite::params![provider, id, window, left, reset],
                )
                .unwrap()
        };
        add("anthropic", "a5", "5h", 0.404, "2026-12-23T12:00:00+00:00");
        add("anthropic", "aw", "weekly", 1.7, "2026-12-25T12:00:00+00:00");
        add("google", "g5", "5h", 0.0, "2026-12-23T18:00:00+00:00");
        add("nobody", "n", "5h", 0.5, "2026-12-23T18:00:00+00:00");
        let now = DateTime::parse_from_rfc3339("2026-12-23T15:00:00Z").unwrap().with_timezone(&Utc);
        let v = plans(saved(&db, &paths), now);
        let all = v["plans"].as_array().unwrap();
        assert_eq!(all.len(), 2, "a provider this Hearth does not know is left out");
        assert_eq!((all[0]["provider"].as_str(), all[0]["windows"].as_array().unwrap().len()), (Some("anthropic"), 2));
        let of = |p: usize, w: usize| {
            let w = &all[p]["windows"][w];
            (w["window"].as_str().unwrap(), w["left_percent"].as_u64().unwrap(), w["over"].as_bool().unwrap())
        };
        assert_eq!([of(0, 0), of(0, 1), of(1, 0)], [("5h", 40, true), ("week", 100, false), ("5h", 0, false)]);
        assert_eq!(all[0]["windows"][0]["changed_at"], "2026-12-23T10:00:00+00:00");
    }
}
