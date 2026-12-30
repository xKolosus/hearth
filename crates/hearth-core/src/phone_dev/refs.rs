//! Where the numbered things of the last look at a phone are, so that `tap p3` finds its place. A number is good only for
//! the screen it was read from: it ends with the lease, after some minutes, and with the first touch or key after it. Only
//! places are kept, never what stood on the screen.

use crate::serve::normalize_device;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const GOOD_FOR_SECS: i64 = 5 * 60;
const LOOK_AGAIN: &str = "Look at the screen again first: hearth phone look";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refs {
    /// The lease of the look: [`crate::serve::PhoneLease::id`].
    pub lease_id: u64,
    pub saved_at: DateTime<Utc>,
    /// The screen's width and height as the phone was held then.
    pub screen: (u32, u32),
    /// The middle of `p1`, `p2` and so on, in pixels.
    pub points: Vec<(u32, u32)>,
}

impl Refs {
    pub fn save(&self, state_dir: &Path, device: &str) -> Result<(), String> {
        let path = path_of(state_dir, device)?;
        let failed = |e: std::io::Error| format!("The numbers of this screen could not be kept: {e}.");
        std::fs::create_dir_all(state_dir.join("phone")).map_err(failed)?;
        let json = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let saved = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, &path));
        if saved.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        saved.map_err(failed)
    }

    /// The numbers of the last look, if they still hold under this lease.
    pub fn load(state_dir: &Path, device: &str, lease_id: u64, now: DateTime<Utc>) -> Result<Refs, String> {
        let Ok(json) = std::fs::read(path_of(state_dir, device)?) else {
            return Err(format!("There are no numbers for the screen as it is now. {LOOK_AGAIN}"));
        };
        let refs: Refs = serde_json::from_slice(&json).map_err(|_| format!("The numbers of the last look cannot be read. {LOOK_AGAIN}"))?;
        let age = now - refs.saved_at;
        // One from the future was written before the clock was set back.
        if refs.lease_id != lease_id || age > Duration::seconds(GOOD_FOR_SECS) || age < Duration::zero() {
            return Err(format!("The numbers are from an earlier look and may point elsewhere by now. {LOOK_AGAIN}"));
        }
        Ok(refs)
    }

    /// The place of number `n`, counted from 1.
    pub fn point(&self, n: u32) -> Result<(u32, u32), String> {
        let at = (n as usize).checked_sub(1).and_then(|i| self.points.get(i));
        at.copied().ok_or_else(|| match self.points.len() {
            0 => format!("The last look found nothing with a number. {LOOK_AGAIN}"),
            1 => "There is no such number: the last look has only p1.".into(),
            most => format!("There is no such number: the last look has p1 to p{most}."),
        })
    }
}

/// Ends the numbers of the last look. Call it before anything that changes the screen, and do not go on when it fails: after
/// a touch an old number points at something else.
pub fn invalidate(state_dir: &Path, device: &str) -> Result<(), String> {
    match std::fs::remove_file(path_of(state_dir, device)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("The numbers of the last look could not be cleared: {e}.")),
        _ => Ok(()),
    }
}

/// A place on the screen as somebody writes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// `@p3`, or `p3`: PowerShell keeps the `@` for itself.
    Ref(u32),
    /// `50% 30%`: from the left, and from the top.
    Percent(f64, f64),
}

impl Target {
    pub fn parse(said: &str) -> Result<Target, String> {
        let said = said.trim();
        let number = said.strip_prefix('@').unwrap_or(said).strip_prefix('p').filter(|n| n.bytes().all(|b| b.is_ascii_digit()));
        if let Some(n) = number.and_then(|n| n.parse::<u32>().ok()).filter(|n| *n > 0) {
            return Ok(Target::Ref(n));
        }
        let part = |p: &str| {
            let digits = p.strip_suffix('%').filter(|d| d.bytes().all(|b| b.is_ascii_digit() || b == b'.'))?;
            digits.parse::<f64>().ok().filter(|n| (0.0..=100.0).contains(n))
        };
        let parts: Vec<&str> = said.split(|c: char| c.is_whitespace() || c == ',').filter(|p| !p.is_empty()).collect();
        if let [x, y] = parts[..] {
            if let (Some(x), Some(y)) = (part(x), part(y)) {
                return Ok(Target::Percent(x, y));
            }
        }
        Err("Say where: a number of the last look, such as p3, or parts of the screen from its left and top, such as 50% 30%.".into())
    }

    /// Its pixel. Only what it needs is asked for: the last look, or the size of the screen as the phone is held.
    pub fn point(
        self,
        screen: impl FnOnce() -> Result<(u32, u32), String>,
        refs: impl FnOnce() -> Result<Refs, String>,
    ) -> Result<(u32, u32), String> {
        match self {
            Target::Ref(n) => {
                let loaded = refs()?;
                if loaded.screen != (0, 0) {
                    let now = screen()?;
                    if now != (0, 0) && now != loaded.screen {
                        return Err(format!("The phone turned since the last look. {LOOK_AGAIN}"));
                    }
                }
                loaded.point(n)
            }
            Target::Percent(x, y) => {
                let (w, h) = screen()?;
                let at = |part: f64, all: u32| ((part / 100.0 * f64::from(all)) as u32).min(all.saturating_sub(1));
                Ok((at(x, w), at(y, h)))
            }
        }
    }
}

/// `<state_dir>/phone/<device>-<hash>.json`. Two names that become the same once `:` is replaced differ in the hash.
fn path_of(state_dir: &Path, device: &str) -> Result<PathBuf, String> {
    let device = normalize_device(device)?;
    let safe: String = device.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    // FNV-1a: the same in every build.
    let hash = device.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Ok(state_dir.join("phone").join(format!("{safe}-{hash:016x}.json")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const PHONE: &str = "emulator-5554";

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 30, 9, 0, 0).unwrap() + Duration::seconds(secs)
    }

    fn refs() -> Refs {
        Refs { lease_id: 7, saved_at: t(0), screen: (1080, 2400), points: vec![(10, 20), (30, 40)] }
    }

    #[test]
    fn numbers_hold_for_their_lease_and_some_minutes() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(Refs::load(tmp.path(), PHONE, 7, t(0)).unwrap_err().contains("hearth phone look"));
        refs().save(tmp.path(), PHONE).unwrap();
        let newer = Refs { points: vec![(1, 2)], ..refs() };
        newer.save(tmp.path(), "localhost:5555").unwrap();
        assert_eq!(Refs::load(tmp.path(), PHONE, 7, t(300)), Ok(newer), "the last look counts, by either name of the phone");
        assert!(Refs::load(tmp.path(), PHONE, 7, t(301)).is_err(), "too old");
        assert!(Refs::load(tmp.path(), PHONE, 7, t(-1)).is_err(), "from the future");
        assert!(Refs::load(tmp.path(), PHONE, 8, t(1)).is_err(), "another lease");
        assert!(Refs::load(tmp.path(), "ZY22", 7, t(1)).is_err(), "another phone");
        assert_eq!(std::fs::read_dir(tmp.path().join("phone")).unwrap().count(), 1, "nothing half written stays");
    }

    #[test]
    fn a_touch_ends_the_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        invalidate(tmp.path(), PHONE).expect("nothing to end");
        refs().save(tmp.path(), PHONE).unwrap();
        invalidate(tmp.path(), PHONE).unwrap();
        assert!(Refs::load(tmp.path(), PHONE, 7, t(1)).is_err());
    }

    #[test]
    fn a_broken_file_is_no_look() {
        let tmp = tempfile::tempdir().unwrap();
        refs().save(tmp.path(), PHONE).unwrap();
        for broken in ["", "{", "[]", r#"{"lease_id":7}"#, r#"{"lease_id":7,"saved_at":"2026-12-30T09:00:00Z","screen":[1,1],"points":[[-1,2]]}"#] {
            std::fs::write(path_of(tmp.path(), PHONE).unwrap(), broken).unwrap();
            assert!(Refs::load(tmp.path(), PHONE, 7, t(1)).unwrap_err().contains("cannot be read"), "{broken}");
        }
    }

    #[test]
    fn a_phones_file_stays_in_its_folder() {
        let dir = Path::new("state");
        let name = |device: &str| path_of(dir, device).unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert!(name("192.168.1.20:5555").starts_with("192_168_1_20_5555-"));
        assert_ne!(name("a:b"), name("a_b"));
        assert_eq!(path_of(dir, "..").unwrap().parent(), Some(dir.join("phone").as_path()));
        assert!(path_of(dir, "../x").is_err() && path_of(dir, "").is_err());
    }

    #[test]
    fn a_place_is_a_number_or_two_parts_of_the_screen() {
        assert_eq!((Target::parse("@p3"), Target::parse(" p12 ")), (Ok(Target::Ref(3)), Ok(Target::Ref(12))));
        for said in ["50% 30%", "50%,30%", " 50% , 30% "] {
            assert_eq!(Target::parse(said), Ok(Target::Percent(50.0, 30.0)), "{said}");
        }
        assert_eq!(Target::parse("12.5% 0%"), Ok(Target::Percent(12.5, 0.0)));
        for bad in ["", "p", "@p0", "p-1", "p+1", "@3", "p99999999999", "50 30", "50%", "101% 1%", "-1% 1%", "nan% 1%", "1e1% 1%", "1% 2% 3%", ".% 1%"] {
            assert!(Target::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_place_becomes_a_pixel_of_the_screen() {
        let at = |said: &str| Target::parse(said).unwrap().point(|| Ok((1080, 2400)), || Ok(refs()));
        assert_eq!((at("p2"), at("50% 30%"), at("100% 100%"), at("0% 0%")), (Ok((30, 40)), Ok((540, 720)), Ok((1079, 2399)), Ok((0, 0))));
        assert!(at("p3").unwrap_err().contains("p1 to p2"));
        assert!(Target::Ref(1).point(|| Ok((2400, 1080)), || Ok(refs())).unwrap_err().contains("turned"));
        let unasked = || Err("asked".to_string());
        assert!(Target::Percent(1.0, 1.0).point(|| Ok((10, 10)), || Err("asked".into())).is_ok(), "no look is needed for it");
        let no_size = Refs { screen: (0, 0), ..refs() };
        assert_eq!(Target::Ref(1).point(unasked, || Ok(no_size)), Ok((10, 20)));
    }
}
