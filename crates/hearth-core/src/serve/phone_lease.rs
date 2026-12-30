//! Who uses which phone: one session at a time drives an emulator or a phone by cable, so two agents never tap on the
//! same screen. A lease lives for minutes and is renewed by use. It ends when its time is over or when the process it
//! names is gone; both are looked at only when somebody asks about a phone, so a lease alone never keeps serve awake.
//! No sockets and no clock: the time and the state of a process come in as arguments.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How long a lease lives after its last use, unless the holder asks for another time.
pub const TTL_SECS: u32 = 120;
pub const MAX_TTL_SECS: u32 = 900;
/// The longest holder text that is kept, in characters.
const MAX_TEXT: usize = 80;
const MAX_DEVICE: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneHolder {
    pub session: String,
    /// Tells two agents of one session apart, such as a subagent from the one that started it.
    #[serde(default)]
    pub seat: Option<String>,
    /// What people call the session.
    #[serde(default)]
    pub name: Option<String>,
    /// A process that lives as long as the holder does. Not the command that asks: that one is gone at once.
    #[serde(default)]
    pub pid: Option<u32>,
}

impl PhoneHolder {
    fn is_same(&self, other: &PhoneHolder) -> bool {
        self.session == other.session && self.seat == other.seat
    }

    fn cleaned(self) -> Result<PhoneHolder, String> {
        let optional = |text: Option<String>| text.map(|t| clean(&t)).filter(|t| !t.is_empty());
        let session = clean(&self.session);
        if session.is_empty() {
            return Err("say which session wants the phone".into());
        }
        Ok(PhoneHolder { session, seat: optional(self.seat), name: optional(self.name), pid: self.pid.filter(|pid| *pid != 0) })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneLease {
    pub device: String,
    pub holder: PhoneHolder,
    /// Another number for each lease, also after serve started again: what was noted under one is not used under the next.
    pub id: u64,
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
}

/// The leases there are now.
#[derive(Debug, Default)]
pub struct PhoneLeaseBook {
    leases: BTreeMap<String, PhoneLease>,
    last_id: u64,
}

impl PhoneLeaseBook {
    /// Gives `device` to `holder`, or renews it. False beside the lease: somebody else has it, and nothing changed.
    pub fn acquire(
        &mut self,
        device: &str,
        holder: PhoneHolder,
        seconds: Option<u32>,
        now: DateTime<Utc>,
        pid_state: impl Fn(u32) -> Option<bool>,
    ) -> Result<(PhoneLease, bool), String> {
        self.drop_ended(now, pid_state);
        let (device, holder) = (normalize_device(device)?, holder.cleaned()?);
        let until = now + Duration::seconds(i64::from(seconds.unwrap_or(TTL_SECS).clamp(1, MAX_TTL_SECS)));
        if let Some(lease) = self.leases.get_mut(&device) {
            if !lease.holder.is_same(&holder) {
                return Ok((lease.clone(), false));
            }
            lease.until = lease.until.max(until);
            lease.holder.pid = holder.pid.or(lease.holder.pid);
            lease.holder.name = holder.name.or(lease.holder.name.take());
            return Ok((lease.clone(), true));
        }
        self.last_id = (self.last_id + 1).max(u64::try_from(now.timestamp_millis()).unwrap_or(0));
        let lease = PhoneLease { device: device.clone(), holder, id: self.last_id, since: now, until };
        self.leases.insert(device, lease.clone());
        Ok((lease, true))
    }

    /// Frees `device`. One that nobody holds is free already.
    pub fn release(
        &mut self,
        device: &str,
        holder: PhoneHolder,
        now: DateTime<Utc>,
        pid_state: impl Fn(u32) -> Option<bool>,
    ) -> Result<(), String> {
        self.drop_ended(now, pid_state);
        let (device, holder) = (normalize_device(device)?, holder.cleaned()?);
        match self.leases.get(&device) {
            Some(lease) if !lease.holder.is_same(&holder) => Err(format!("Not yours to free. {}", conflict_message(lease, now))),
            _ => {
                self.leases.remove(&device);
                Ok(())
            }
        }
    }

    pub fn leases(&mut self, now: DateTime<Utc>, pid_state: impl Fn(u32) -> Option<bool>) -> Vec<PhoneLease> {
        self.drop_ended(now, pid_state);
        self.leases.values().cloned().collect()
    }

    /// A process that cannot be told about counts as there: its lease then ends with its time.
    fn drop_ended(&mut self, now: DateTime<Utc>, pid_state: impl Fn(u32) -> Option<bool>) {
        self.leases.retain(|_, lease| lease.until > now && lease.holder.pid.is_none_or(|pid| pid_state(pid) != Some(false)));
    }
}

/// What to tell a session that wants a phone somebody else has.
pub fn conflict_message(lease: &PhoneLease, now: DateTime<Utc>) -> String {
    let holder = &lease.holder;
    let who = match (&holder.name, &holder.seat) {
        (Some(name), Some(seat)) => format!("\"{name}\" (session {}, {seat})", holder.session),
        (Some(name), None) => format!("\"{name}\" (session {})", holder.session),
        (None, Some(seat)) => format!("session {} ({seat})", holder.session),
        (None, None) => format!("session {}", holder.session),
    };
    let left = (lease.until - now).num_seconds().max(1);
    let left = match (left / 60, left % 60) {
        (0, secs) => format!("{secs} s"),
        (mins, 0) => format!("{mins} min"),
        (mins, secs) => format!("{mins} min {secs} s"),
    };
    format!("{} is in use by {who}. It is free in {left} unless they go on using it. Wait, or use another phone.", lease.device)
}

/// Whether adb may be given this as a phone's name: nothing in it is an option or means anything to a shell.
pub(crate) fn is_device_name(raw: &str) -> bool {
    let is_plain = |b: u8| b.is_ascii_alphanumeric() || b"._:-".contains(&b);
    (1..=MAX_DEVICE).contains(&raw.len()) && !raw.starts_with('-') && raw.bytes().all(is_plain)
}

/// One name for each phone. An emulator that adb reaches by its port on this PC is the one it lists as `emulator-…`: that
/// name has the port before it.
pub fn normalize_device(raw: &str) -> Result<String, String> {
    let device = raw.trim();
    if !is_device_name(device) {
        return Err("that is no phone's name: it has up to 64 letters, digits and . _ : - and does not start with -".into());
    }
    let port = device.split_once(':').filter(|(host, _)| host.eq_ignore_ascii_case("localhost") || *host == "127.0.0.1");
    match port.and_then(|(_, port)| port.parse::<u16>().ok()) {
        Some(port) if (5555..=5585).contains(&port) && port % 2 == 1 => Ok(format!("emulator-{}", port - 1)),
        _ => Ok(device.to_string()),
    }
}

/// One line without anything that a screen would not show as it is.
fn clean(text: &str) -> String {
    let hides = |c: char| c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{061C}' | '\u{FEFF}');
    let shown: String = text.chars().filter(|c| !hides(*c)).collect();
    shown.trim().chars().take(MAX_TEXT).collect::<String>().trim_end().to_string()
}
