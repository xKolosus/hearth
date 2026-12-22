//! When mail may wake an idle session: one pure policy, fed with what serve's waker read (the switch, the lock,
//! the session, its mail, the quota) and answering Deliver or Hold with the reason. No I/O here, so every guard is
//! tested on its own, like the scan planner.

use super::needs_action::NeedsAction;
use crate::model::Provider;
use crate::run_mode::RunMode;
use crate::serve::LockState;
use serde::{Deserialize, Serialize};

/// The off switch (`hearth mail auto on|off`, kept in anvil.json). Off until Cosmin turns it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoSwitch {
    #[default]
    Off,
    On,
}

impl AutoSwitch {
    pub fn label(self) -> &'static str {
        match self {
            AutoSwitch::Off => "off",
            AutoSwitch::On => "on",
        }
    }
}

/// The guards' limits (Cosmin, 14 Dec: as proposed, no quiet hours). Kept in anvil.json; a missing field takes
/// its default. Percentages are whole numbers so the settings stay comparable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeliveryLimits {
    /// A session is woken only after this long without a turn.
    pub idle_minutes: u32,
    /// At most this many woken turns per session in any hour.
    pub turns_per_hour: u32,
    /// No wake for mail this deep in a reply chain, so two agents cannot ping-pong.
    pub max_depth: u32,
    /// Claude: no wake past this much of the weekly limit used.
    pub claude_weekly_max_used_pct: u8,
    /// Claude: no wake past this much of the 5-hour limit used.
    pub claude_five_hour_max_used_pct: u8,
    /// agy: no wake with less than this much of the model group's 5-hour window left.
    pub agy_five_hour_min_left_pct: u8,
}

impl DeliveryLimits {
    /// The default reply depth past which mail wakes no one and keeps no turn going.
    pub const DEFAULT_MAX_DEPTH: u32 = 3;
}

impl Default for DeliveryLimits {
    fn default() -> Self {
        DeliveryLimits {
            idle_minutes: 3,
            turns_per_hour: 4,
            max_depth: Self::DEFAULT_MAX_DEPTH,
            claude_weekly_max_used_pct: 92,
            claude_five_hour_max_used_pct: 85,
            agy_five_hour_min_left_pct: 20,
        }
    }
}

/// The quota that matters for a wake, as far as it is known. Unknown is not held: the turn limit still bounds it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct QuotaView {
    pub claude_weekly_used_pct: Option<f64>,
    pub claude_five_hour_used_pct: Option<f64>,
    pub agy_five_hour_left_pct: Option<f64>,
}

/// Everything the policy looks at for one session with unread mail.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeliveryInputs {
    pub auto: AutoSwitch,
    pub lock: LockState,
    pub provider: Provider,
    /// A live process owns the session (Claude's registry, a Hearth run, its CLI or a fresh transcript): resuming it
    /// would fork the transcript. The waker reads the cheap signs first and the rest (`session_guard::open_state`)
    /// only for a session every other guard lets through.
    pub session_open: bool,
    /// Seconds since the session's last turn.
    pub idle_secs: i64,
    /// Woken turns this session had in the last hour (held ones do not count).
    pub turns_last_hour: u32,
    /// The shallowest unread message's depth: one message a person wrote is reason enough to wake.
    pub depth: u32,
    /// What the most demanding unread message asks for.
    pub needs_action: NeedsAction,
    pub quota: QuotaView,
}

/// How a woken turn may act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TurnMode {
    /// Read, think, reply by mail; tools that edit are refused.
    AnswerOnly,
    /// A message asked for work: the session's own permission mode, never always-proceed.
    SessionOwn,
}

impl TurnMode {
    pub fn for_needs(needs: NeedsAction) -> TurnMode {
        match needs {
            NeedsAction::None => TurnMode::AnswerOnly,
            NeedsAction::Write | NeedsAction::Build => TurnMode::SessionOwn,
        }
    }

    /// The runner's mode for this turn. Answer-only is agy's plan mode and Claude's default permission mode (in
    /// `-p` it refuses what settings do not allow); `own` is the mode the session keeps beside its composer. The
    /// request is always sent without skip-permissions, whatever the mode.
    pub fn run_mode(self, provider: Provider, own: RunMode) -> RunMode {
        match (self, provider) {
            (TurnMode::AnswerOnly, Provider::Google) => RunMode::Plan,
            (TurnMode::AnswerOnly, Provider::Anthropic) => RunMode::Default,
            (TurnMode::AnswerOnly, _) => RunMode::Plan,
            (TurnMode::SessionOwn, _) => own,
        }
    }
}

/// Why mail waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HoldReason {
    AutoOff,
    TimedRun,
    SessionOpen,
    /// Whether the session is open could not be told (a sign could not be read): never resumed on a guess.
    OpenUnknown,
    NotIdle,
    DepthLimit,
    TurnLimit,
    ClaudeQuota,
    AgyQuota,
}

impl HoldReason {
    pub const ALL: [HoldReason; 9] = [
        HoldReason::AutoOff,
        HoldReason::TimedRun,
        HoldReason::SessionOpen,
        HoldReason::OpenUnknown,
        HoldReason::NotIdle,
        HoldReason::DepthLimit,
        HoldReason::TurnLimit,
        HoldReason::ClaudeQuota,
        HoldReason::AgyQuota,
    ];

    pub fn db_text(self) -> &'static str {
        match self {
            HoldReason::AutoOff => "auto_off",
            HoldReason::TimedRun => "timed_run",
            HoldReason::SessionOpen => "session_open",
            HoldReason::OpenUnknown => "open_unknown",
            HoldReason::NotIdle => "not_idle",
            HoldReason::DepthLimit => "depth_limit",
            HoldReason::TurnLimit => "turn_limit",
            HoldReason::ClaudeQuota => "claude_quota",
            HoldReason::AgyQuota => "agy_quota",
        }
    }

    /// As `hearth mail log` shows it.
    pub fn label(self) -> &'static str {
        match self {
            HoldReason::AutoOff => "held: auto off",
            HoldReason::TimedRun => "held: timed run",
            HoldReason::SessionOpen => "held: session open",
            HoldReason::OpenUnknown => "held: open state unknown",
            HoldReason::NotIdle => "held: not idle yet",
            HoldReason::DepthLimit => "held: reply depth",
            HoldReason::TurnLimit => "held: turns this hour",
            HoldReason::ClaudeQuota => "held: Claude quota",
            HoldReason::AgyQuota => "held: agy quota",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Decision {
    Deliver { mode: TurnMode },
    Hold(HoldReason),
}

impl Decision {
    /// The decision's text in hearth.db (`auto_turns.reason`): one mapping for both arms.
    pub fn db_text(self) -> &'static str {
        match self {
            Decision::Deliver { mode: TurnMode::AnswerOnly } => "answer_only",
            Decision::Deliver { mode: TurnMode::SessionOwn } => "session_own",
            Decision::Hold(r) => r.db_text(),
        }
    }

    pub fn from_db_text(s: &str) -> Option<Decision> {
        let delivers = [TurnMode::AnswerOnly, TurnMode::SessionOwn].map(|mode| Decision::Deliver { mode });
        let holds = HoldReason::ALL.map(Decision::Hold);
        delivers.into_iter().chain(holds).find(|d| d.db_text() == s.trim())
    }

    pub fn label(self) -> &'static str {
        match self {
            Decision::Deliver { mode: TurnMode::AnswerOnly } => "answer only",
            Decision::Deliver { mode: TurnMode::SessionOwn } => "session's own mode",
            Decision::Hold(r) => r.label(),
        }
    }
}

/// The rules, in order: the switch, the machine, the session, the chain, the rate, the quota. The first that
/// fails holds the mail; with none failing, the most demanding message sets the turn's mode.
pub fn decide(i: &DeliveryInputs, limits: &DeliveryLimits) -> Decision {
    let hold = Decision::Hold;
    if i.auto == AutoSwitch::Off {
        return hold(HoldReason::AutoOff);
    }
    if i.lock == LockState::Timed {
        return hold(HoldReason::TimedRun);
    }
    if i.session_open {
        return hold(HoldReason::SessionOpen);
    }
    if i.idle_secs < i64::from(limits.idle_minutes) * 60 {
        return hold(HoldReason::NotIdle);
    }
    if i.depth >= limits.max_depth {
        return hold(HoldReason::DepthLimit);
    }
    if i.turns_last_hour >= limits.turns_per_hour {
        return hold(HoldReason::TurnLimit);
    }
    if let Some(r) = quota_hold(i.provider, &i.quota, limits) {
        return hold(r);
    }
    Decision::Deliver { mode: TurnMode::for_needs(i.needs_action) }
}

/// Each provider is held only by its own quota.
fn quota_hold(provider: Provider, q: &QuotaView, limits: &DeliveryLimits) -> Option<HoldReason> {
    let past = |v: Option<f64>, max: u8| v.is_some_and(|v| v > f64::from(max));
    match provider {
        Provider::Anthropic => (past(q.claude_weekly_used_pct, limits.claude_weekly_max_used_pct)
            || past(q.claude_five_hour_used_pct, limits.claude_five_hour_max_used_pct))
        .then_some(HoldReason::ClaudeQuota),
        Provider::Google => q
            .agy_five_hour_left_pct
            .is_some_and(|left| left < f64::from(limits.agy_five_hour_min_left_pct))
            .then_some(HoldReason::AgyQuota),
        Provider::OpenCode
        | Provider::OpenRouter
        | Provider::Mistral
        | Provider::Groq
        | Provider::GoogleApi
        | Provider::Vercel
        | Provider::Added(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session every guard lets through: auto on, free machine, closed, idle 10 min, fresh chain, no turns yet.
    fn ok(provider: Provider) -> DeliveryInputs {
        DeliveryInputs {
            auto: AutoSwitch::On,
            lock: LockState::Free,
            provider,
            session_open: false,
            idle_secs: 600,
            turns_last_hour: 0,
            depth: 0,
            needs_action: NeedsAction::None,
            quota: QuotaView::default(),
        }
    }

    fn decide_default(i: DeliveryInputs) -> Decision {
        decide(&i, &DeliveryLimits::default())
    }

    const ANSWER: Decision = Decision::Deliver { mode: TurnMode::AnswerOnly };
    const OWN: Decision = Decision::Deliver { mode: TurnMode::SessionOwn };

    #[test]
    fn the_defaults_are_cosmins_limits() {
        let l = DeliveryLimits::default();
        assert_eq!((l.idle_minutes, l.turns_per_hour, l.max_depth), (3, 4, 3));
        assert_eq!((l.claude_weekly_max_used_pct, l.claude_five_hour_max_used_pct, l.agy_five_hour_min_left_pct), (92, 85, 20));
        assert_eq!(AutoSwitch::default(), AutoSwitch::Off, "off until switched on");
    }

    #[test]
    fn a_closed_idle_session_with_plain_mail_is_woken_to_answer_only() {
        for p in [Provider::Anthropic, Provider::Google] {
            assert_eq!(decide_default(ok(p)), ANSWER);
        }
    }

    #[test]
    fn flagged_mail_runs_in_the_sessions_own_mode() {
        for needs in [NeedsAction::Write, NeedsAction::Build] {
            assert_eq!(decide_default(DeliveryInputs { needs_action: needs, ..ok(Provider::Anthropic) }), OWN);
        }
    }

    #[test]
    fn the_switch_off_holds_everything() {
        let i = DeliveryInputs { auto: AutoSwitch::Off, ..ok(Provider::Google) };
        assert_eq!(decide_default(i), Decision::Hold(HoldReason::AutoOff));
    }

    #[test]
    fn a_timed_lock_holds_but_a_build_lock_does_not() {
        let timed = DeliveryInputs { lock: LockState::Timed, ..ok(Provider::Anthropic) };
        assert_eq!(decide_default(timed), Decision::Hold(HoldReason::TimedRun));
        // A woken turn is network-bound and light: an ordinary build beside it is fine.
        assert_eq!(decide_default(DeliveryInputs { lock: LockState::Held, ..ok(Provider::Anthropic) }), ANSWER);
    }

    #[test]
    fn an_open_session_is_never_resumed() {
        let i = DeliveryInputs { session_open: true, ..ok(Provider::Anthropic) };
        assert_eq!(decide_default(i), Decision::Hold(HoldReason::SessionOpen));
    }

    #[test]
    fn a_session_is_woken_only_after_three_idle_minutes() {
        let at = |secs| decide_default(DeliveryInputs { idle_secs: secs, ..ok(Provider::Google) });
        assert_eq!(at(0), Decision::Hold(HoldReason::NotIdle));
        assert_eq!(at(179), Decision::Hold(HoldReason::NotIdle));
        assert_eq!(at(180), ANSWER);
        assert_eq!(at(i64::MAX), ANSWER, "never active");
    }

    #[test]
    fn a_reply_chain_stops_waking_at_depth_three() {
        let at = |depth| decide_default(DeliveryInputs { depth, ..ok(Provider::Anthropic) });
        assert_eq!(at(2), ANSWER);
        assert_eq!(at(3), Decision::Hold(HoldReason::DepthLimit));
        assert_eq!(at(9), Decision::Hold(HoldReason::DepthLimit));
    }

    #[test]
    fn at_most_four_woken_turns_an_hour() {
        let at = |turns| decide_default(DeliveryInputs { turns_last_hour: turns, ..ok(Provider::Anthropic) });
        assert_eq!(at(3), ANSWER);
        assert_eq!(at(4), Decision::Hold(HoldReason::TurnLimit));
    }

    #[test]
    fn claude_is_held_past_92_percent_weekly_or_85_percent_five_hour() {
        let with = |weekly, five| {
            let quota = QuotaView { claude_weekly_used_pct: weekly, claude_five_hour_used_pct: five, ..QuotaView::default() };
            decide_default(DeliveryInputs { quota, ..ok(Provider::Anthropic) })
        };
        assert_eq!(with(Some(92.0), Some(85.0)), ANSWER, "at the limit is not past it");
        assert_eq!(with(Some(92.5), None), Decision::Hold(HoldReason::ClaudeQuota));
        assert_eq!(with(None, Some(86.0)), Decision::Hold(HoldReason::ClaudeQuota));
        assert_eq!(with(None, None), ANSWER, "unknown quota is not held");
    }

    #[test]
    fn agy_is_held_with_under_20_percent_of_its_five_hour_window_left() {
        let with = |left| {
            let quota = QuotaView { agy_five_hour_left_pct: left, ..QuotaView::default() };
            decide_default(DeliveryInputs { quota, ..ok(Provider::Google) })
        };
        assert_eq!(with(Some(20.0)), ANSWER);
        assert_eq!(with(Some(19.9)), Decision::Hold(HoldReason::AgyQuota));
        assert_eq!(with(None), ANSWER);
    }

    #[test]
    fn each_provider_is_held_only_by_its_own_quota() {
        let spent = QuotaView {
            claude_weekly_used_pct: Some(99.0),
            claude_five_hour_used_pct: Some(99.0),
            agy_five_hour_left_pct: Some(1.0),
        };
        assert_eq!(decide_default(DeliveryInputs { quota: spent, ..ok(Provider::Anthropic) }), Decision::Hold(HoldReason::ClaudeQuota));
        assert_eq!(decide_default(DeliveryInputs { quota: spent, ..ok(Provider::Google) }), Decision::Hold(HoldReason::AgyQuota));
        let claude_spent = QuotaView { agy_five_hour_left_pct: None, ..spent };
        assert_eq!(decide_default(DeliveryInputs { quota: claude_spent, ..ok(Provider::Google) }), ANSWER);
    }

    #[test]
    fn the_first_failing_guard_names_the_hold() {
        let all_bad = DeliveryInputs {
            auto: AutoSwitch::On,
            lock: LockState::Timed,
            provider: Provider::Anthropic,
            session_open: true,
            idle_secs: 0,
            turns_last_hour: 9,
            depth: 9,
            needs_action: NeedsAction::Build,
            quota: QuotaView { claude_weekly_used_pct: Some(100.0), ..QuotaView::default() },
        };
        let order = [
            HoldReason::TimedRun,
            HoldReason::SessionOpen,
            HoldReason::NotIdle,
            HoldReason::DepthLimit,
            HoldReason::TurnLimit,
            HoldReason::ClaudeQuota,
        ];
        let mut i = all_bad;
        for expected in order {
            assert_eq!(decide_default(i), Decision::Hold(expected));
            match expected {
                HoldReason::TimedRun => i.lock = LockState::Free,
                HoldReason::SessionOpen => i.session_open = false,
                HoldReason::NotIdle => i.idle_secs = 600,
                HoldReason::DepthLimit => i.depth = 0,
                HoldReason::TurnLimit => i.turns_last_hour = 0,
                HoldReason::ClaudeQuota => i.quota = QuotaView::default(),
                _ => unreachable!(),
            }
        }
        assert_eq!(decide_default(i), OWN);
    }

    #[test]
    fn limits_from_settings_replace_the_defaults() {
        let strict = DeliveryLimits { idle_minutes: 11, turns_per_hour: 1, max_depth: 1, ..DeliveryLimits::default() };
        assert_eq!(decide(&ok(Provider::Google), &strict), Decision::Hold(HoldReason::NotIdle), "idle 10 of 11 min");
        let i = DeliveryInputs { idle_secs: 660, depth: 1, ..ok(Provider::Google) };
        assert_eq!(decide(&i, &strict), Decision::Hold(HoldReason::DepthLimit));
        let i = DeliveryInputs { idle_secs: 660, turns_last_hour: 1, ..ok(Provider::Google) };
        assert_eq!(decide(&i, &strict), Decision::Hold(HoldReason::TurnLimit));
        let partial: DeliveryLimits = serde_json::from_str(r#"{"turns_per_hour": 2}"#).unwrap();
        assert_eq!(partial, DeliveryLimits { turns_per_hour: 2, ..DeliveryLimits::default() });
    }

    #[test]
    fn answer_only_is_plan_for_agy_and_the_default_mode_for_claude() {
        for own in [RunMode::Default, RunMode::Plan] {
            assert_eq!(TurnMode::AnswerOnly.run_mode(Provider::Google, own), RunMode::Plan);
            assert_eq!(TurnMode::AnswerOnly.run_mode(Provider::Anthropic, own), RunMode::Default);
            for p in [Provider::Google, Provider::Anthropic] {
                assert_eq!(TurnMode::SessionOwn.run_mode(p, own), own, "the session's own mode");
            }
        }
        assert_eq!(TurnMode::for_needs(NeedsAction::None), TurnMode::AnswerOnly);
    }

    #[test]
    fn every_decision_round_trips_through_its_db_text() {
        let mut all = vec![ANSWER, OWN];
        all.extend(HoldReason::ALL.map(Decision::Hold));
        for d in all {
            assert_eq!(Decision::from_db_text(d.db_text()), Some(d), "{d:?}");
            assert!(!d.label().is_empty());
        }
        assert_eq!(Decision::from_db_text("skip_permissions"), None);
        assert_eq!(Decision::Hold(HoldReason::SessionOpen).label(), "held: session open");
    }
}
