//! Whether each assistant's own program is signed in, asked of the program itself. Hearth never sees a password, and of
//! the answers it keeps only what the setup page says.

use crate::config::{probe_claude_login, resolve_binary, CliLogin, HearthConfig};
use crate::model::Provider;
use chrono::{DateTime, Utc};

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

/// Asks the program. Takes a second as a rule and much longer on a busy PC: never on the UI thread. Uses no tokens.
pub fn check(provider: Provider, cfg: &HearthConfig) -> SignIn {
    let Some(bin) = program(provider, cfg) else { return SignIn::NotInstalled };
    match provider {
        Provider::Anthropic => match probe_claude_login(&bin) {
            Some(login) => claude(&login, Utc::now()),
            None => SignIn::Unknown("It did not say whether it is signed in".to_string()),
        },
        // agy has no command that says; signed out, it lists no models.
        Provider::Google => match crate::model_lists::agy_lists_models(&bin) {
            Ok(true) => SignIn::In(String::new()),
            Ok(false) => SignIn::Out("Not signed in, or no connection".to_string()),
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
    fn a_program_that_is_not_there_is_not_installed() {
        let mut cfg = HearthConfig::default();
        cfg.anthropic.binary_path = "no-such-program-for-hearth".into();
        assert_eq!(check(Provider::Anthropic, &cfg), SignIn::NotInstalled);
        assert_eq!(check(Provider::Groq, &cfg), SignIn::NotInstalled);
    }
}
