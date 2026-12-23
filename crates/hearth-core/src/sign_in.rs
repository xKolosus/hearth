//! Whether each assistant's own program is signed in, asked of the program itself. Hearth never sees a password, and of
//! the answers it keeps only what the setup page says.

use crate::config::{launch_provider_login, login_args, probe_claude_login, resolve_binary, CliLogin, HearthConfig};
use crate::model::{hide_console_window, Provider};
use chrono::{DateTime, Utc};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The providers reached through a program of their own that signs in.
pub const PROGRAMS: [Provider; 3] = [Provider::Anthropic, Provider::Google, Provider::OpenCode];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    NotInstalled,
    /// Signed in, with what there is to add ("ends in 21d").
    In(String),
    /// Not signed in, or no longer.
    Out(String),
    /// The program did not say.
    Unknown(String),
}

/// The maker's own page that says how to install `provider`'s program.
pub fn install_page(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Anthropic => Some("https://code.claude.com/docs/en/setup"),
        Provider::Google => Some("https://antigravity.google/docs/cli"),
        Provider::OpenCode => Some("https://opencode.ai/docs"),
        _ => None,
    }
}

/// The maker's own command that installs `provider`'s program from PowerShell. Their pages show the one for other systems
/// first, which fails on Windows.
pub fn install_command(provider: Provider) -> Option<&'static str> {
    match provider {
        Provider::Anthropic if cfg!(windows) => Some("irm https://claude.ai/install.ps1 | iex"),
        Provider::Google if cfg!(windows) => Some("irm https://antigravity.google/cli/install.ps1 | iex"),
        _ => None,
    }
}

/// Where `provider`'s program is, if it is installed.
pub fn program(provider: Provider, cfg: &HearthConfig) -> Option<String> {
    let set = &cfg.provider(provider).binary_path;
    match provider {
        Provider::OpenCode => resolve_binary(set).or_else(crate::opencode::resolve_opencode_binary),
        Provider::Anthropic | Provider::Google => resolve_binary(set),
        _ => None,
    }
}

/// The providers this PC can use: their program is installed, or there is a key. Asks no program, so it is quick; a
/// sign-in that has ended shows when it is used.
pub fn set_up(cfg: &HearthConfig) -> Vec<Provider> {
    let keys = crate::key_store::key_statuses(cfg);
    let has_key = |p: Provider| keys.iter().any(|k| k.provider == p && k.found);
    let usable = |p: &Provider| cfg.provider(*p).enabled && (has_key(*p) || program(*p, cfg).is_some());
    cfg.providers().into_iter().filter(usable).collect()
}

/// How long a sign-in may wait for the person in the browser.
const SIGN_IN_CAP: Duration = Duration::from_secs(10 * 60);

/// The programs that wait for the person in the browser.
static WAITING: Mutex<Vec<(Provider, Child)>> = Mutex::new(Vec::new());

/// Whether the browser is all `provider`'s sign-in needs. OpenCode asks in a terminal which provider it is for.
pub fn in_browser_only(provider: Provider) -> bool {
    matches!(provider, Provider::Anthropic | Provider::Google)
}

/// Signs in with no terminal: the program opens the browser and ends when the person is done there. Returns then, so
/// never on the UI thread. `None` when there is nothing to say yet: a newer try took its place, or the program could
/// not go on by itself and a terminal opened for it.
pub fn in_browser(provider: Provider, cfg: &HearthConfig) -> Option<SignIn> {
    let Some(bin) = program(provider, cfg) else { return Some(SignIn::NotInstalled) };
    let mut cmd = Command::new(bin);
    // Its input stays open: it also takes a code typed there.
    cmd.args(login_args(provider)).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    hide_console_window(&mut cmd);
    match wait_for(provider, cmd, SIGN_IN_CAP) {
        Ended::Replaced => None,
        Ended::Failed => launch_provider_login(provider, cfg).err().map(SignIn::Unknown),
        Ended::Done | Ended::TooLong => Some(check(provider, cfg)),
    }
}

/// Ends the sign-ins that still wait: when Hearth closes, nobody listens to them any more.
pub fn stop_waiting() {
    stop(|_| true);
}

fn stop(which: impl Fn(Provider) -> bool) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    waiting.retain_mut(|(p, child)| {
        if which(*p) {
            let _ = child.kill();
            let _ = child.wait();
        }
        !which(*p)
    });
}

#[derive(Debug, PartialEq)]
enum Ended {
    Done,
    Failed,
    TooLong,
    Replaced,
}

fn wait_for(provider: Provider, mut cmd: Command, cap: Duration) -> Ended {
    stop(|p| p == provider);
    let Ok(child) = cmd.spawn() else { return Ended::Failed };
    let (id, since) = (child.id(), Instant::now());
    WAITING.lock().unwrap_or_else(PoisonError::into_inner).push((provider, child));
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = waiting.iter().position(|(_, c)| c.id() == id) else { return Ended::Replaced };
        let ended = match waiting[at].1.try_wait() {
            Ok(Some(status)) if status.success() => Ended::Done,
            Ok(None) if since.elapsed() < cap => continue,
            Ok(None) => {
                let _ = waiting[at].1.kill();
                Ended::TooLong
            }
            _ => Ended::Failed,
        };
        waiting.remove(at);
        return ended;
    }
}

/// Asks the program. Takes a second as a rule and much longer on a busy PC: never on the UI thread. Uses no tokens.
pub fn check(provider: Provider, cfg: &HearthConfig) -> SignIn {
    let Some(bin) = program(provider, cfg) else { return SignIn::NotInstalled };
    match provider {
        // Its first start on a PC can take longer than Hearth waits: asked again before anything is said.
        Provider::Anthropic => match probe_claude_login(&bin).or_else(|| probe_claude_login(&bin)) {
            Some(login) => claude(&login, Utc::now()),
            None => SignIn::Unknown("It did not say whether it is signed in".to_string()),
        },
        Provider::Google => match crate::model_lists::agy_signed_in(&bin).map_or_else(|| crate::model_lists::agy_lists_models(&bin), Ok) {
            Ok(true) => SignIn::In("No end date given".to_string()),
            Ok(false) => SignIn::Out("Not signed in".to_string()),
            Err(e) => SignIn::Unknown(e),
        },
        _ => {
            let mut cmd = crate::opencode::command_for_script_or_bin(&bin);
            cmd.arg("auth");
            match crate::model_lists::output_of(cmd, "list") {
                Ok(text) => opencode(&text),
                Err(e) => SignIn::Unknown(e),
            }
        }
    }
}

fn claude(login: &CliLogin, now: DateTime<Utc>) -> SignIn {
    match (login.problem(now), login.expires) {
        // One that ends soon still works: signing in again is what the person is told.
        (Some(problem), _) => {
            let mut text = problem;
            text[..1].make_ascii_uppercase();
            SignIn::Out(text)
        }
        (None, Some(at)) => SignIn::In(format!("Ends in {}", crate::model::format_until(Some(at), now))),
        (None, None) => SignIn::In(String::new()),
    }
}

/// `opencode auth list` ends with "5 credentials": only that number is read.
fn opencode(text: &str) -> SignIn {
    let words: Vec<&str> = text.split_whitespace().collect();
    let count = words.windows(2).rev().find(|w| w[1].starts_with("credential")).and_then(|w| w[0].parse::<usize>().ok());
    match count {
        Some(0) => SignIn::Out("Not signed in to any provider".to_string()),
        Some(1) => SignIn::In("1 provider".to_string()),
        Some(n) => SignIn::In(format!("{n} providers")),
        None => SignIn::Unknown("It did not say whether it is signed in".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn claudes_answer_says_how_long_the_sign_in_lasts() {
        let now = Utc::now();
        let at = |signed_in, days: i64| CliLogin { signed_in, expires: Some(now + Duration::days(days)) };
        assert!(matches!(claude(&at(true, 20), now), SignIn::In(t) if t.starts_with("Ends in ")));
        assert_eq!(claude(&at(true, -1), now), SignIn::Out("Sign-in has ended".into()));
        assert_eq!(claude(&at(false, 20), now), SignIn::Out("Not signed in".into()));
        assert_eq!(claude(&CliLogin { signed_in: true, expires: None }, now), SignIn::In(String::new()));
    }

    #[test]
    fn opencodes_list_is_read_for_its_number_only() {
        let list = "\u{250c}  Credentials ~\\.local\\share\\opencode\\auth.json\n\u{25cf}  Groq api\n\u{25cf}  Mistral api\n\u{2514}  2 credentials\n";
        assert_eq!(opencode(list), SignIn::In("2 providers".into()));
        assert_eq!(opencode("\u{2514}  0 credentials"), SignIn::Out("Not signed in to any provider".into()));
        assert_eq!(opencode("\u{1b}[90m\u{2514}\u{1b}[39m  1 credentials"), SignIn::In("1 provider".into()));
        assert!(matches!(opencode("something else"), SignIn::Unknown(_)));
    }

    #[test]
    #[cfg(windows)]
    fn a_sign_in_ends_with_its_program_a_newer_one_or_the_time() {
        let run = |line: &str| {
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/d", "/c", line]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
            hide_console_window(&mut cmd);
            cmd
        };
        // `pause` waits on the input, which stays open.
        let long = std::time::Duration::from_secs(60);
        assert_eq!(wait_for(Provider::Mistral, run("exit 0"), long), Ended::Done);
        assert_eq!(wait_for(Provider::Mistral, run("exit 1"), long), Ended::Failed);
        assert_eq!(wait_for(Provider::Mistral, run("pause"), std::time::Duration::from_millis(300)), Ended::TooLong);
        let pause = run("pause");
        let first = std::thread::spawn(move || wait_for(Provider::Groq, pause, long));
        while !WAITING.lock().unwrap().iter().any(|(p, _)| *p == Provider::Groq) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(wait_for(Provider::Groq, run("exit 0"), long), Ended::Done);
        assert_eq!(first.join().unwrap(), Ended::Replaced);
    }

    #[test]
    fn a_program_that_is_not_there_is_not_installed() {
        let mut cfg = HearthConfig::default();
        cfg.anthropic.binary_path = "no-such-program-for-hearth".into();
        assert_eq!(check(Provider::Anthropic, &cfg), SignIn::NotInstalled);
        assert_eq!(check(Provider::Groq, &cfg), SignIn::NotInstalled);
    }
}
