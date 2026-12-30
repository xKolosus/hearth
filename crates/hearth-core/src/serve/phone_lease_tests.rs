//! Who gets a phone and for how long: the book alone, then through the service.

use super::phone_lease::{conflict_message, normalize_device, PhoneHolder, PhoneLease, PhoneLeaseBook, MAX_TTL_SECS, TTL_SECS};
use super::protocol::{Request, Response};
use super::service::{Service, SystemRam};
use crate::anvil::{Budget, Policy, Scheduler};
use crate::db::HearthDb;
use crate::os::SystemProbe;
use chrono::{DateTime, Duration, TimeZone, Utc};

const PHONE: &str = "emulator-5554";

fn t(secs: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 9, 0, 0).unwrap() + Duration::seconds(secs)
}

fn who(session: &str) -> PhoneHolder {
    PhoneHolder { session: session.into(), seat: None, name: None, pid: None }
}

fn seated(session: &str, seat: &str) -> PhoneHolder {
    PhoneHolder { seat: Some(seat.into()), ..who(session) }
}

fn runs(_: u32) -> Option<bool> {
    Some(true)
}

fn take(book: &mut PhoneLeaseBook, device: &str, holder: PhoneHolder, secs: Option<u32>, at: i64) -> (PhoneLease, bool) {
    book.acquire(device, holder, secs, t(at), runs).unwrap()
}

#[test]
fn a_phone_has_one_holder_and_the_other_is_told_who_and_how_long() {
    let mut book = PhoneLeaseBook::default();
    let named = PhoneHolder { name: Some("Fix the login".into()), ..who("s-1") };
    let (mine, yours) = take(&mut book, PHONE, named, None, 0);
    assert!(yours);
    assert_eq!((mine.since, mine.until), (t(0), t(i64::from(TTL_SECS))));
    let (theirs, yours) = take(&mut book, PHONE, who("s-2"), Some(900), 20);
    assert!(!yours);
    assert_eq!(theirs, mine, "asking changes nothing");
    assert_eq!(
        conflict_message(&theirs, t(20)),
        "emulator-5554 is in use by \"Fix the login\" (session s-1). It is free in 1 min 40 s unless they go on using it. Wait, or use another phone."
    );
    let plain = PhoneLease { holder: seated("s-1", "helper"), ..theirs };
    assert!(conflict_message(&plain, t(60)).contains("in use by session s-1 (helper). It is free in 1 min unless"));
    assert!(conflict_message(&plain, t(119)).contains("free in 1 s "));
}

#[test]
fn two_phones_have_nothing_to_do_with_each_other() {
    let mut book = PhoneLeaseBook::default();
    let (a, _) = take(&mut book, PHONE, who("s-1"), None, 0);
    let (b, yours) = take(&mut book, "ZY22", who("s-2"), None, 0);
    assert!(yours && a.id != b.id);
    book.release("ZY22", who("s-2"), t(1), runs).unwrap();
    assert_eq!(book.leases(t(1), runs), [a]);
}

#[test]
fn use_renews_a_lease_never_shortens_it_and_keeps_its_id() {
    let mut book = PhoneLeaseBook::default();
    let (first, _) = take(&mut book, PHONE, PhoneHolder { name: Some("A".into()), pid: Some(7), ..who("s-1") }, Some(600), 0);
    let (same, yours) = take(&mut book, PHONE, who("s-1"), Some(10), 5);
    assert!(yours);
    assert_eq!(same, first, "ten seconds are less than what is left, and what is not said again stays");
    let (later, _) = take(&mut book, PHONE, who("s-1"), Some(60), 590);
    assert_eq!((later.id, later.since, later.until), (first.id, t(0), t(650)));
}

#[test]
fn nobody_gets_a_phone_for_longer_than_the_most() {
    let mut book = PhoneLeaseBook::default();
    assert_eq!(take(&mut book, PHONE, who("s-1"), Some(u32::MAX), 0).0.until, t(i64::from(MAX_TTL_SECS)));
    assert_eq!(take(&mut book, "ZY22", who("s-1"), Some(0), 0).0.until, t(1));
}

#[test]
fn a_lease_ends_with_its_time_and_the_next_has_another_id() {
    let mut book = PhoneLeaseBook::default();
    let (first, _) = take(&mut book, PHONE, who("s-1"), None, 0);
    assert!(!take(&mut book, PHONE, who("s-2"), None, 119).1);
    let (second, yours) = take(&mut book, PHONE, who("s-2"), None, 120);
    assert!(yours && second.id > first.id);
    assert!(book.leases(t(240), runs).is_empty());
    // Serve started again: its book is empty, and what was noted under the old id is still not taken for the new one's.
    let (after, _) = take(&mut PhoneLeaseBook::default(), PHONE, who("s-1"), None, 300);
    assert!(after.id > second.id);
}

#[test]
fn a_lease_ends_with_its_process_but_not_when_that_cannot_be_told() {
    let mut book = PhoneLeaseBook::default();
    take(&mut book, PHONE, PhoneHolder { pid: Some(7), ..who("s-1") }, None, 0);
    assert_eq!(book.leases(t(1), |_| None).len(), 1);
    assert!(book.acquire(PHONE, who("s-2"), None, t(2), |pid| Some(pid != 7)).unwrap().1);
    // Without a process only the time ends it, whatever is said of others.
    assert_eq!(book.leases(t(100), |_| Some(false)).len(), 1);
    assert!(book.leases(t(122), |_| Some(false)).is_empty());
}

#[test]
fn two_seats_of_one_session_are_two_holders() {
    let mut book = PhoneLeaseBook::default();
    take(&mut book, PHONE, seated("s-1", "a"), None, 0);
    assert!(!take(&mut book, PHONE, seated("s-1", "b"), None, 1).1);
    assert!(!take(&mut book, PHONE, who("s-1"), None, 1).1);
    assert!(take(&mut book, PHONE, seated("s-1", "a"), None, 1).1);
}

#[test]
fn only_its_holder_frees_a_phone() {
    let mut book = PhoneLeaseBook::default();
    book.release(PHONE, who("s-2"), t(0), runs).expect("nobody has it");
    take(&mut book, PHONE, who("s-1"), None, 0);
    let refused = book.release(PHONE, who("s-2"), t(1), runs).unwrap_err();
    assert!(refused.contains("in use by session s-1"), "{refused}");
    assert_eq!(book.leases(t(1), runs).len(), 1);
    book.release(PHONE, who("s-1"), t(1), runs).unwrap();
    assert!(book.leases(t(1), runs).is_empty());
}

#[test]
fn an_emulator_is_the_same_phone_by_either_name() {
    for (raw, name) in [
        ("localhost:5555", "emulator-5554"),
        ("127.0.0.1:5555", "emulator-5554"),
        ("LOCALHOST:5585", "emulator-5584"),
        (" emulator-5556 ", "emulator-5556"),
        ("localhost:5556", "localhost:5556"),
        ("localhost:5587", "localhost:5587"),
        ("192.168.1.20:5555", "192.168.1.20:5555"),
        ("ZY22_a.b", "ZY22_a.b"),
    ] {
        assert_eq!(normalize_device(raw).as_deref(), Ok(name), "{raw}");
    }
    for bad in ["", " ", "-s", "a b", "a;b", "a/b", "a\nb", "é", "x".repeat(65).as_str()] {
        assert!(normalize_device(bad).is_err(), "{bad:?}");
    }
    assert!(normalize_device(&"x".repeat(64)).is_ok());
    let mut book = PhoneLeaseBook::default();
    take(&mut book, "localhost:5555", who("s-1"), None, 0);
    assert!(!take(&mut book, PHONE, who("s-2"), None, 1).1);
}

#[test]
fn a_holders_words_stay_on_one_short_line() {
    let mut book = PhoneLeaseBook::default();
    let holder = PhoneHolder { session: "s\n-1\u{1b}".into(), seat: Some(" \u{202E} ".into()), name: Some("é".repeat(200)), pid: Some(0) };
    let (lease, _) = take(&mut book, PHONE, holder, None, 0);
    assert_eq!((lease.holder.session.as_str(), &lease.holder.seat, lease.holder.pid), ("s-1", &None, None));
    assert_eq!(lease.holder.name, Some("é".repeat(80)));
    assert!(book.acquire(PHONE, who("\n\t"), None, t(0), runs).is_err());
}

#[test]
fn serve_keeps_the_leases_and_sleeps_on() {
    let tmp = tempfile::tempdir().unwrap();
    let db = HearthDb::open_path(&tmp.path().join("hearth.db")).unwrap();
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
    let mut s = Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), None).unwrap();
    let stamp = s.queue_stamp();
    let acquire = |session: &str, pid| Request::PhoneAcquire { device: PHONE.into(), holder: PhoneHolder { pid, ..who(session) }, seconds: None };
    let Response::PhoneLease { lease, yours: true } = s.handle(acquire("s-1", Some(std::process::id())), t(0)) else { panic!("not given") };
    assert!(!s.wants_ticks(), "a phone in use is no reason to tick");
    assert_eq!(s.queue_stamp(), stamp, "and no news for the queue");
    assert_eq!(s.handle(acquire("s-2", None), t(1)), Response::PhoneLease { lease: lease.clone(), yours: false });
    assert_eq!(s.handle(Request::PhoneLeases, t(1)), Response::PhoneLeases { leases: vec![lease] });
    let release = |session: &str| Request::PhoneRelease { device: PHONE.into(), holder: who(session) };
    assert!(matches!(s.handle(release("s-2"), t(2)), Response::Error { .. }));
    assert_eq!(s.handle(release("s-1"), t(2)), Response::Ok);
    assert_eq!(s.handle(Request::PhoneLeases, t(2)), Response::PhoneLeases { leases: vec![] });
    // No process has this id.
    s.handle(acquire("s-1", Some(0xFFFF_FFF0)), t(3));
    assert_eq!(s.handle(Request::PhoneLeases, t(3)), Response::PhoneLeases { leases: vec![] });
    let odd = Request::PhoneAcquire { device: "-s".into(), holder: who("s-1"), seconds: None };
    assert!(matches!(s.handle(odd, t(4)), Response::Error { .. }));
}

/// After the PC slept, slots are forgiven the pause. A phone is not kept for anybody meanwhile.
#[test]
fn a_pause_does_not_lengthen_a_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let db = HearthDb::open_path(&tmp.path().join("hearth.db")).unwrap();
    let sched = Scheduler::new(Budget::for_machine(6, 16 * 1024), Policy::default());
    let mut s = Service::new(sched, db, Box::new(SystemProbe), Box::new(SystemRam), None).unwrap();
    s.watch_for_pauses(t(0));
    s.handle(Request::PhoneAcquire { device: PHONE.into(), holder: who("s-1"), seconds: None }, t(0));
    assert_eq!(s.handle(Request::PhoneLeases, t(3600)), Response::PhoneLeases { leases: vec![] });
}
