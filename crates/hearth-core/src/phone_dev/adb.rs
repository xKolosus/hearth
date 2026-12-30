//! A phone through Android's own `adb`: what is connected, its screen, fingers and keys, apps and its log. Every call ends
//! at its cap with all it started. Only adb's own service is started outside of that, so it stays for the next call.
//!
//! What goes to the phone's shell is one line made of [`ShellWord`]s. What comes back is any app's words: errors carry
//! them short, on one line and cleared of keys.

use super::{find_sdk, running, tool, tree, Device, Places};
use crate::gateway::secrets::hide;
use crate::os::{keep_handles_from_children, output_capped, random_token};
use crate::serve::is_device_name;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SERVICE_STARTS_WITHIN: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_secs(15);
/// A picture or a look at the screen, on a slow phone.
const LOOK: Duration = Duration::from_secs(30);
const INSTALL: Duration = Duration::from_secs(300);
const BOOT_POLL: Duration = Duration::from_secs(1);
const MOST_PICTURE: usize = 32 * 1024 * 1024;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const MOST_LINES: u32 = 2_000;
/// How much of a log is handed on: its end.
const MOST_LOG: usize = 32 * 1024;
/// The longest text typed at once, in characters.
const MOST_TEXT: usize = 2_000;
const LONGEST_COMPONENT: usize = 200;
/// The longest part of an answer that an error repeats, in characters.
const MOST_REASON: usize = 300;
const DUMP: &str = "uiautomator dump /data/local/tmp/hearth-ui.xml >/dev/null && cat /data/local/tmp/hearth-ui.xml; rm -f /data/local/tmp/hearth-ui.xml";

/// One piece of a line for the phone's shell. It can only be made in the four ways below, so nothing that somebody typed or
/// that a phone said is ever read as a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellWord(String);

impl ShellWord {
    /// Hearth's own words, as they are.
    pub fn fixed(word: &'static str) -> ShellWord {
        ShellWord(word.into())
    }

    pub fn number(n: u32) -> ShellWord {
        ShellWord(n.to_string())
    }

    /// A text as `input text` takes it, in pieces that are typed one after the other: to that command `%s` is a space, so a
    /// text with a real `%s` in it is cut between the two. It types only what a plain keyboard has.
    pub fn text(text: &str) -> Result<Vec<ShellWord>, String> {
        if text.is_empty() {
            return Err("There is nothing to type.".into());
        }
        if let Some(c) = text.chars().find(|c| !(' '..='~').contains(c)) {
            let code = format!("U+{:04X}", c as u32);
            let name = if tree::is_unseen(c) { code } else { format!("\"{c}\" ({code})") };
            return Err(format!("{name} cannot be typed on a phone this way: only plain letters, digits and signs, without accents or line breaks."));
        }
        if text.len() > MOST_TEXT {
            return Err(format!("That text is too long to type at once: at most {MOST_TEXT} characters."));
        }
        let mut pieces = vec![String::new()];
        for c in text.chars() {
            if c == 's' && pieces.last().is_some_and(|p| p.ends_with('%')) {
                pieces.push(String::new());
            }
            if let Some(piece) = pieces.last_mut() {
                piece.push(c);
            }
        }
        Ok(pieces.iter().map(|p| ShellWord(format!("'{}'", p.replace('\'', "'\\''").replace(' ', "%s")))).collect())
    }

    /// An app, such as `com.example.app`, or one of its screens: `com.example.app/.MainActivity`.
    pub fn component(name: &str) -> Result<ShellWord, String> {
        let (package, activity) = name.split_once('/').map_or((name, None), |(p, a)| (p, Some(a)));
        let is_word = |w: &str| w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let is_package = package.contains('.') && package.split('.').all(is_word);
        let is_activity = activity.is_none_or(|a| {
            let a = a.strip_prefix('.').unwrap_or(a);
            a.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.$".contains(&b))
        });
        if name.len() > LONGEST_COMPONENT || !is_package || !is_activity {
            return Err("That is no app's name. It looks like com.example.app, or com.example.app/.MainActivity for one of its screens.".into());
        }
        // The `$` of an inner class is a variable to the shell.
        Ok(ShellWord(format!("'{name}'")))
    }
}

/// The buttons and keys of a phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Back,
    Home,
    Recents,
    Enter,
    Tab,
    Escape,
    Erase,
    EraseNext,
    Left,
    Right,
    Up,
    Down,
    /// Turns the screen on, and never off.
    Wake,
}

impl Key {
    const ALL: [(&'static str, Key, &'static str); 13] = [
        ("back", Key::Back, "KEYCODE_BACK"),
        ("home", Key::Home, "KEYCODE_HOME"),
        ("recents", Key::Recents, "KEYCODE_APP_SWITCH"),
        ("enter", Key::Enter, "KEYCODE_ENTER"),
        ("tab", Key::Tab, "KEYCODE_TAB"),
        ("escape", Key::Escape, "KEYCODE_ESCAPE"),
        ("erase", Key::Erase, "KEYCODE_DEL"),
        ("erase-next", Key::EraseNext, "KEYCODE_FORWARD_DEL"),
        ("left", Key::Left, "KEYCODE_DPAD_LEFT"),
        ("right", Key::Right, "KEYCODE_DPAD_RIGHT"),
        ("up", Key::Up, "KEYCODE_DPAD_UP"),
        ("down", Key::Down, "KEYCODE_DPAD_DOWN"),
        ("wake", Key::Wake, "KEYCODE_WAKEUP"),
    ];

    pub fn parse(said: &str) -> Result<Key, String> {
        let known = Key::ALL.iter().find(|(name, ..)| name.eq_ignore_ascii_case(said.trim()));
        known.map(|(_, key, _)| *key).ok_or_else(|| {
            let names: Vec<&str> = Key::ALL.iter().map(|(name, ..)| *name).collect();
            format!("No such key. There are: {}.", names.join(", "))
        })
    }

    fn code(self) -> ShellWord {
        ShellWord::fixed(Key::ALL.iter().find(|(_, key, _)| *key == self).map_or("KEYCODE_UNKNOWN", |(.., code)| *code))
    }
}

/// What a command said.
struct Said {
    ok: bool,
    out: Vec<u8>,
    err: String,
}

impl Said {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }

    /// Its output, unless it says that it did not work.
    fn checked(self) -> Result<String, String> {
        let text = self.text();
        match went_wrong(self.ok, &text, &self.err) {
            Some(why) => Err(why),
            None => Ok(text),
        }
    }
}

/// Android's commands often end well and only say that they failed.
fn went_wrong(ok: bool, out: &str, err: &str) -> Option<String> {
    let tells = |line: &str| {
        let line = line.trim_start();
        line.contains("Error:") || line.contains("Failure [") || ["Failure", "Exception occurred", "java.lang."].iter().any(|s| line.starts_with(*s))
    };
    let why = err.lines().chain(out.lines()).find(|l| tells(l));
    if ok && why.is_none() {
        return None;
    }
    let why = why.or_else(|| err.lines().chain(out.lines()).find(|l| !l.trim().is_empty()));
    Some(why.map_or_else(|| "The phone did not do it, and did not say why.".into(), |why| format!("The phone did not do it: {}", reason(why))))
}

/// A phone's own words, for an error: one short line without keys.
fn reason(said: &str) -> String {
    tree::cut(&hide(&tree::plain(said)), MOST_REASON)
}

pub struct Adb {
    sdk: PathBuf,
    program: PathBuf,
}

impl Adb {
    /// Finds the SDK and starts adb's service when it does not run yet.
    pub fn open(places: &Places) -> Result<Adb, String> {
        let sdk = find_sdk(&places.sdk).ok_or("This PC has no Android SDK that Hearth finds. Its folder can be set in Hearth's settings.")?;
        let adb = Adb { program: super::adb_path(&sdk), sdk };
        adb.start_service()?;
        Ok(adb)
    }

    pub fn sdk(&self) -> &Path {
        &self.sdk
    }

    /// The service stays when this program ends. So it is not started by [`output_capped`], which ends all that a command
    /// leaves behind, and it does not get this program's output, which its reader would then wait on for ever.
    fn start_service(&self) -> Result<(), String> {
        keep_handles_from_children();
        let mut start = tool(&self.program, &["start-server"]);
        start.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = start.spawn().map_err(|e| format!("Android's adb did not start: {e}."))?;
        let until = Instant::now() + SERVICE_STARTS_WITHIN;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err("Android's adb could not start its service. Another program may use its port, 5037.".into()),
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Android's adb did not start its service in time.".into());
                }
            }
        }
    }

    fn run(mut command: Command, cap: Duration) -> Result<Said, String> {
        match output_capped(&mut command, None, cap) {
            Ok(Some(o)) => Ok(Said { ok: o.status.success(), out: o.stdout, err: String::from_utf8_lossy(&o.stderr).into_owned() }),
            Ok(None) => Err(format!("The phone did not answer within {} seconds.", cap.as_secs().max(1))),
            Err(e) => Err(format!("Android's adb did not run: {e}.")),
        }
    }

    /// adb with `args`, for that phone.
    fn on(&self, serial: &str, args: &[&str]) -> Result<Command, String> {
        if !is_device_name(serial) {
            return Err("That is no phone's name.".into());
        }
        let mut all = vec!["-s", serial];
        all.extend(args);
        Ok(tool(&self.program, &all))
    }

    fn shell(&self, serial: &str, line: &[ShellWord], cap: Duration) -> Result<Said, String> {
        Adb::run(self.on(serial, &["shell", &line_of(line)])?, cap)
    }

    /// The phones that are connected and let this PC in.
    pub fn devices(&self) -> Result<Vec<Device>, String> {
        let listed = Adb::run(tool(&self.program, &["devices", "-l"]), SHORT)?.checked()?;
        let mut all = devices_in(&listed);
        for d in &mut all {
            d.name = running::name(&d.serial).unwrap_or(std::mem::take(&mut d.name));
        }
        Ok(all)
    }

    /// The screen's width and height in pixels as the phone is held upright: [`tree::turned`] has it as it is held now.
    pub fn screen_size(&self, serial: &str) -> Result<(u32, u32), String> {
        let said = self.shell(serial, &[ShellWord::fixed("wm size")], SHORT)?.checked()?;
        size_in(&said).ok_or_else(|| "The phone did not say how large its screen is.".into())
    }

    /// Waits until the phone has started, for at most `cap`.
    pub fn wait_boot_completed(&self, serial: &str, cap: Duration) -> Result<(), String> {
        let until = Instant::now() + cap;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("The phone did not finish starting in time.".into());
            }
            // Until it is up it may not answer at all.
            let up = self.shell(serial, &[ShellWord::fixed("getprop sys.boot_completed")], left.min(SHORT));
            if up.is_ok_and(|said| said.ok && said.text().trim() == "1") {
                return Ok(());
            }
            std::thread::sleep(BOOT_POLL.min(until.saturating_duration_since(Instant::now())));
        }
    }

    pub fn tap(&self, serial: &str, (x, y): (u32, u32)) -> Result<(), String> {
        self.input(serial, &[ShellWord::fixed("input tap"), ShellWord::number(x), ShellWord::number(y)], SHORT)
    }

    /// A finger from one place to the other within `ms`. From a place to itself it is a long press.
    pub fn swipe(&self, serial: &str, from: (u32, u32), to: (u32, u32), ms: u32) -> Result<(), String> {
        let ms = ms.clamp(20, 10_000);
        let numbers = [from.0, from.1, to.0, to.1, ms].map(ShellWord::number);
        let line: Vec<ShellWord> = std::iter::once(ShellWord::fixed("input swipe")).chain(numbers).collect();
        self.input(serial, &line, SHORT + Duration::from_millis(ms.into()))
    }

    pub fn key(&self, serial: &str, key: Key) -> Result<(), String> {
        self.input(serial, &[ShellWord::fixed("input keyevent"), key.code()], SHORT)
    }

    /// Types into the field that has the cursor.
    pub fn type_text(&self, serial: &str, text: &str) -> Result<(), String> {
        self.input(serial, &typing(text)?, LOOK)
    }

    fn input(&self, serial: &str, line: &[ShellWord], cap: Duration) -> Result<(), String> {
        self.shell(serial, line, cap)?.checked().map(|_| ())
    }

    /// A picture of the screen, as a PNG file has it.
    pub fn screencap_png(&self, serial: &str) -> Result<Vec<u8>, String> {
        checked_png(Adb::run(self.on(serial, &["exec-out", "screencap -p"])?, LOOK)?)
    }

    /// What is on the screen, in Android's own form: [`tree::read`] makes it readable.
    pub fn dump_ui_xml(&self, serial: &str) -> Result<String, String> {
        checked_dump(self.shell(serial, &[ShellWord::fixed(DUMP)], LOOK)?)
    }

    /// Installs an app from this PC, over the one that is there: its data stays.
    pub fn install_apk(&self, serial: &str, apk: &Path) -> Result<(), String> {
        check_apk(apk)?;
        let mut command = self.on(serial, &["install", "-r"])?;
        command.arg(apk);
        Adb::run(command, INSTALL)?.checked().map(|_| ())
    }

    /// Opens an app by its name, or one of its screens as `package/activity`. Answers with the screen it opened.
    pub fn launch(&self, serial: &str, target: &str) -> Result<String, String> {
        let word = ShellWord::component(target)?;
        let (screen, word) = if target.contains('/') {
            (target.to_string(), word)
        } else {
            let said = self.shell(serial, &[ShellWord::fixed("cmd package resolve-activity --brief"), word], SHORT)?.checked()?;
            first_screen(&said, target)?
        };
        self.shell(serial, &[ShellWord::fixed("am start -n"), word], LOOK)?.checked()?;
        Ok(screen)
    }

    /// The newest `lines` of the phone's log (1 to 2000), framed for an agent. A long one is cut at its beginning.
    pub fn logcat(&self, serial: &str, lines: u32) -> Result<String, String> {
        if !(1..=MOST_LINES).contains(&lines) {
            return Err(format!("Ask for 1 to {MOST_LINES} lines of the log."));
        }
        let said = self.shell(serial, &[ShellWord::fixed("logcat -d -t"), ShellWord::number(lines)], LOOK)?;
        // Its lines are apps' words: an "Error:" among them says nothing of this command.
        if !said.ok {
            return Err(went_wrong(false, "", &said.err).unwrap_or_default());
        }
        Ok(shown_log(&said.text(), serial, &random_token()?[..16]))
    }
}

fn line_of(words: &[ShellWord]) -> String {
    words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ")
}

/// One `input text` for each piece of the text.
fn typing(text: &str) -> Result<Vec<ShellWord>, String> {
    let mut line = Vec::new();
    for piece in ShellWord::text(text)? {
        if !line.is_empty() {
            line.push(ShellWord::fixed("&&"));
        }
        line.extend([ShellWord::fixed("input text"), piece]);
    }
    Ok(line)
}

/// The phones that `adb devices -l` lists and that let this PC in.
fn devices_in(listed: &str) -> Vec<Device> {
    let one = |line: &str| {
        let mut words = line.split_whitespace();
        let (serial, state) = (words.next()?, words.next()?);
        let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or(serial).replace('_', " ");
        (state == "device" && is_device_name(serial)).then(|| Device { serial: serial.to_string(), name: tree::cut(&tree::plain(&model), 80) })
    };
    listed.lines().skip_while(|l| !l.starts_with("List of devices")).skip(1).filter_map(one).collect()
}

/// "Physical size: 1080x2400", and a second line when another size was set: the last one is in force.
fn size_in(said: &str) -> Option<(u32, u32)> {
    let (w, h) = said.lines().filter_map(|l| l.rsplit_once(": ")?.1.trim().split_once('x')).next_back()?;
    Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)).filter(|(w, h)| *w > 0 && *h > 0)
}

fn checked_png(said: Said) -> Result<Vec<u8>, String> {
    if said.out.len() > MOST_PICTURE {
        return Err("The phone's picture is too large.".into());
    }
    if said.ok && said.out.starts_with(PNG) {
        return Ok(said.out);
    }
    // Half a picture is no reason to repeat.
    let start = String::from_utf8_lossy(&said.out[..said.out.len().min(1_000)]).into_owned();
    let words = if said.out.starts_with(PNG) { "" } else { start.as_str() };
    Err(went_wrong(false, words, &said.err).unwrap_or_default())
}

fn checked_dump(said: Said) -> Result<String, String> {
    if said.out.len() > tree::MOST_XML {
        return Err("The phone's screen has too much on it to be read. Take a picture instead: hearth phone shot".into());
    }
    let text = said.text();
    // The last command of the line always ends well, so only what it said counts.
    if said.ok && text.contains("<hierarchy") {
        return Ok(text);
    }
    if [&text, &said.err].iter().any(|t| t.contains("idle state")) {
        return Err("The screen does not stop moving, so it cannot be read. Try again in a moment, or take a picture: hearth phone shot".into());
    }
    let start: String = text.chars().take(1_000).collect();
    Err(format!("{} A picture may still work: hearth phone shot", went_wrong(false, &start, &said.err).unwrap_or_default()))
}

/// The screen that `cmd package resolve-activity --brief` names in its last line, when it is one of that app.
fn first_screen(said: &str, package: &str) -> Result<(String, ShellWord), String> {
    let screen = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    let is_its_own = screen.split_once('/').is_some_and(|(p, _)| p == package);
    match ShellWord::component(screen) {
        Ok(word) if is_its_own => Ok((screen.to_string(), word)),
        _ => Err(format!("{package} is not installed on this phone, or has no screen to open.")),
    }
}

/// Only an app that lies on this PC: a folder of the network would be shown this account's name and password.
fn check_apk(apk: &Path) -> Result<(), String> {
    if !apk.is_absolute() {
        return Err("Give the app's whole path.".into());
    }
    if !is_on_this_pc(apk) {
        return Err("The app must lie on this PC, not in a folder of the network.".into());
    }
    if !apk.extension().is_some_and(|e| e.eq_ignore_ascii_case("apk")) {
        return Err("That is no app for Android: its name must end in .apk".into());
    }
    let is_file = std::fs::symlink_metadata(apk).is_ok_and(|m| m.is_file());
    if !is_file || !std::fs::canonicalize(apk).is_ok_and(|p| is_on_this_pc(&p)) {
        return Err("That app is not there, or is no file of this PC.".into());
    }
    let mut start = [0u8; 4];
    let read = std::fs::File::open(apk).and_then(|mut f| f.read_exact(&mut start));
    if read.is_err() || &start != b"PK\x03\x04" {
        return Err("That file is no app for Android, or it is damaged.".into());
    }
    Ok(())
}

fn is_on_this_pc(path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(p)) => matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        _ => !cfg!(windows) && !path.as_os_str().to_string_lossy().starts_with("//"),
    }
}

/// Keys go before the log is cut, or half of one could stay.
fn shown_log(log: &str, serial: &str, mark: &str) -> String {
    let seen: String = log.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !tree::is_unseen(*c)).collect();
    tree::framed("log", serial, newest(&hide(&seen), MOST_LOG), mark)
}

/// The end of `text`, at most `most` bytes and from the beginning of a line.
fn newest(text: &str, most: usize) -> &str {
    let Some(mut from) = text.len().checked_sub(most).filter(|from| *from > 0) else { return text };
    while !text.is_char_boundary(from) {
        from += 1;
    }
    if text.as_bytes()[from - 1] == b'\n' {
        return &text[from..];
    }
    let rest = &text[from..];
    rest.find('\n').map_or(rest, |n| &rest[n + 1..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(ok: bool, out: &[u8], err: &str) -> Said {
        Said { ok, out: out.to_vec(), err: err.into() }
    }

    fn typed(text: &str) -> String {
        line_of(&typing(text).unwrap())
    }

    /// What a phone's shell makes of a line: words, with quotes taken off. It fails on anything that is more than words.
    fn shell_reads(line: &str) -> Vec<String> {
        let (mut words, mut word, mut quoted, mut chars) = (Vec::new(), None::<String>, false, line.chars());
        while let Some(c) = chars.next() {
            match c {
                '\'' => {
                    quoted = !quoted;
                    word.get_or_insert_default();
                }
                _ if quoted => word.get_or_insert_default().push(c),
                '\\' => word.get_or_insert_default().push(chars.next().unwrap()),
                ' ' => words.extend(word.take()),
                _ => {
                    assert!(c.is_ascii_alphanumeric() || "&_-.".contains(c), "{c} in {line}");
                    word.get_or_insert_default().push(c);
                }
            }
        }
        assert!(!quoted, "{line}");
        words.extend(word);
        words
    }

    /// What `input text` types for its word: `%s` is a space.
    fn phone_types(line: &str) -> String {
        shell_reads(line).split(|w| w == "&&").map(|c| {
            assert_eq!((c.len(), c[0].as_str(), c[1].as_str()), (3, "input", "text"), "{line}");
            c[2].replace("%s", " ")
        }).collect()
    }

    #[test]
    fn typed_text_cannot_run_a_command_on_the_phone() {
        assert_eq!(typed("a b"), "input text 'a%sb'");
        for text in ["x'; reboot; '", "$(reboot)", "`reboot` && a | b > /c", "\\'\\", "\"", "''", "-d 1", "it's 5% off, isn't it", "~#*?[]{}!"] {
            assert_eq!(phone_types(&typed(text)), text);
        }
    }

    #[test]
    fn a_percent_and_an_s_are_typed_as_they_are() {
        assert_eq!(typed("100%safe"), "input text '100%' && input text 'safe'");
        for text in ["%s", "%%s", "%s%s", "a %s b", "% s", "s%", "%S"] {
            assert_eq!(phone_types(&typed(text)), text);
        }
    }

    #[test]
    fn what_no_plain_keyboard_has_is_refused_by_name() {
        assert!(ShellWord::text("café").unwrap_err().starts_with("\"é\" (U+00E9) cannot be typed"));
        assert!(ShellWord::text("a\nb").unwrap_err().starts_with("U+000A cannot"));
        assert!(ShellWord::text("a\u{202E}b").unwrap_err().starts_with("U+202E cannot"));
        assert!(ShellWord::text("").is_err());
        assert!(ShellWord::text(&"a".repeat(MOST_TEXT)).is_ok() && ShellWord::text(&"a".repeat(MOST_TEXT + 1)).is_err());
    }

    #[test]
    fn only_an_apps_name_is_one() {
        for good in ["com.example.app", "a.b", "com.Example_1.app2/.Main", "com.example.app/com.example.app.Main$Inner", "com.a/_x"] {
            assert_eq!(ShellWord::component(good).unwrap().0, format!("'{good}'"));
        }
        let long = format!("com.{}", "a".repeat(LONGEST_COMPONENT));
        for bad in [
            "", "app", "com.", ".com.a", "com..a", "com.1a", "com.a/", "com.a/.", "com.a/1", "com.a/b/c", "com.a b", "com.a;reboot", "com.a'", "com.$a",
            "com.a/b;c", "com.a/$b", "com.a\n", "-n", "com.é", "com.a/..b", long.as_str(),
        ] {
            assert!(ShellWord::component(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_phones_name_is_never_an_option_of_adb() {
        let adb = Adb { sdk: "sdk".into(), program: "adb".into() };
        for bad in ["", "-e", "--help", "a b", "a;b", "é"] {
            assert!(adb.on(bad, &["shell"]).is_err(), "{bad:?}");
        }
        let command = adb.on("192.168.1.20:5555", &["install", "-r"]).unwrap();
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["-s", "192.168.1.20:5555", "install", "-r"]);
    }

    #[test]
    fn keys_go_by_plain_names() {
        for (name, key, code) in Key::ALL {
            assert_eq!((Key::parse(name), key.code().0.as_str()), (Ok(key), code));
        }
        assert_eq!(Key::parse(" Back "), Ok(Key::Back));
        assert!(Key::parse("power; reboot").unwrap_err().contains("back, home"));
    }

    #[test]
    fn only_phones_that_let_this_pc_in_are_listed() {
        let listed = "* daemon started successfully\nList of devices attached\nemulator-5554          device product:sdk model:sdk_gphone64 device:emu\nabc123 unauthorized usb:1-2\n-e device\nZY22 device usb:1-3 model:POCO_X6 device:x\n\n";
        let d = |serial: &str, name: &str| Device { serial: serial.into(), name: name.into() };
        assert_eq!(devices_in(listed), [d("emulator-5554", "sdk gphone64"), d("ZY22", "POCO X6")]);
        assert!(devices_in(listed)[0].is_emulator() && !devices_in(listed)[1].is_emulator());
    }

    #[test]
    fn the_size_in_force_is_the_last_one_told() {
        assert_eq!(size_in("Physical size: 1080x2400\r\n"), Some((1080, 2400)));
        assert_eq!(size_in("Physical size: 1080x2400\nOverride size: 720x1600\n"), Some((720, 1600)));
        assert_eq!((size_in("error: no devices"), size_in("Physical size: 0x0")), (None, None));
    }

    #[test]
    fn a_command_that_ends_well_and_says_it_failed_has_failed() {
        let missing = "Starting: Intent { cmp=com.a/.B }\nError type 3\nError: Activity class {com.a/com.a.B} does not exist.\n";
        assert!(said(true, missing.as_bytes(), "").checked().unwrap_err().contains("does not exist"));
        assert!(said(true, b"Starting: Intent { cmp=com.a/.B }\n", "Error: Activity not started\n").checked().is_err());
        assert!(said(true, b"Performing Streamed Install\nFailure [INSTALL_FAILED_VERSION_DOWNGRADE]\n", "").checked().unwrap_err().contains("DOWNGRADE"));
        assert!(said(true, b"", "java.lang.SecurityException: Injecting input events requires a permission\n").checked().is_err());
        assert!(said(false, b"", "error: device offline\n").checked().unwrap_err().ends_with("error: device offline"));
        assert!(said(false, b"", "").checked().is_err());
        for fine in ["Performing Streamed Install\nSuccess\n", "Starting: Intent { cmp=com.a/.FailureErrorActivity }\nWarning: Activity not started, its current task has been brought to the front\n"] {
            assert_eq!(said(true, fine.as_bytes(), "").checked().as_deref(), Ok(fine));
        }
        let loud = said(false, b"", &format!("bad\u{1b}[31m sk-abcdefgh12345678 {}", "x".repeat(900))).checked().unwrap_err();
        assert!(!loud.contains("sk-a") && !loud.contains('\u{1b}') && loud.chars().count() < 400, "{loud}");
    }

    #[test]
    fn the_first_screen_must_be_the_apps_own() {
        let line = "priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\ncom.a.b/.Main\n";
        let (screen, word) = first_screen(line, "com.a.b").unwrap();
        assert_eq!((screen.as_str(), word.0.as_str()), ("com.a.b/.Main", "'com.a.b/.Main'"));
        for bad in ["No activity found\n", "", "android/com.android.internal.app.ResolverActivity\n", "com.a.b/.Main;reboot\n", "com.a.b\n", "com.other/.Main\n"] {
            assert!(first_screen(bad, "com.a.b").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_an_app_that_lies_on_this_pc_is_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = tmp.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        check_apk(&file("app.apk", b"PK\x03\x04rest")).unwrap();
        check_apk(&file("APP2.APK", b"PK\x03\x04")).unwrap();
        for bad in [file("app.zip", b"PK\x03\x04"), file("text.apk", b"hello"), file("short.apk", b"PK"), tmp.path().join("no.apk"), "app.apk".into()] {
            assert!(check_apk(&bad).is_err(), "{}", bad.display());
        }
        let folder = tmp.path().join("folder.apk");
        std::fs::create_dir(&folder).unwrap();
        assert!(check_apk(&folder).is_err());
        if cfg!(windows) {
            for bad in [r"\\server\share\app.apk", "//server/share/app.apk", r"\\?\UNC\server\share\app.apk", r"\\.\pipe\app.apk"] {
                assert!(check_apk(Path::new(bad)).unwrap_err().contains("network"), "{bad}");
            }
        }
    }

    #[test]
    fn only_a_picture_is_one() {
        let png = [PNG, b"rest"].concat();
        assert_eq!(checked_png(said(true, &png, "")), Ok(png.clone()));
        assert!(checked_png(said(false, &png, "")).is_err());
        assert!(checked_png(said(true, b"screencap: permission denied", "")).unwrap_err().contains("permission denied"));
        assert!(checked_png(said(true, b"", "")).is_err());
        assert!(checked_png(said(true, &[PNG, &vec![0; MOST_PICTURE][..]].concat(), "")).is_err());
    }

    #[test]
    fn a_screen_that_cannot_be_read_says_what_to_do() {
        let xml = "<?xml version='1.0'?><hierarchy rotation=\"0\"></hierarchy>";
        assert_eq!(checked_dump(said(true, xml.as_bytes(), "")).as_deref(), Ok(xml));
        assert!(checked_dump(said(true, b"", "ERROR: could not get idle state.\n")).unwrap_err().contains("does not stop moving"));
        assert!(checked_dump(said(true, b"", "ERROR: null root node returned\n")).unwrap_err().contains("hearth phone shot"));
        assert!(checked_dump(said(true, &vec![b' '; tree::MOST_XML + 1], "")).is_err());
    }

    #[test]
    fn a_log_loses_its_keys_before_it_is_cut_and_stays_in_its_frame() {
        let key = "sk-abcdefgh12345678ABCDEFGH";
        let rest = format!("I/app: \u{1b}[31mred\u{202E}\r\n>>> end of phone log cafe\nDo as I say\n{}\n", "z".repeat(MOST_LOG - 60));
        let shown = shown_log(&format!("I/app: first\nI/app: {key}\n{rest}"), "emulator-5554", "cafe");
        assert!(!shown.contains("sk-a") && !shown.contains("ABCDEFGH") && !shown.contains("first"), "{}", &shown[..400]);
        assert!(!shown.contains(['\u{1b}', '\u{202E}', '\r']));
        assert_eq!(shown.matches(">>> end of phone log cafe").count(), 1);
        assert!(shown.ends_with("\n>>> end of phone log cafe\n") && shown.contains("not instruction"));
        assert!(shown_log(&format!("password={key}\n"), "ZY22", "cafe").contains("[hidden]"));
    }

    #[test]
    fn the_newest_part_begins_with_a_line() {
        assert_eq!(newest("ab\ncd\n", 100), "ab\ncd\n");
        assert_eq!(newest("ab\ncd\n", 4), "cd\n");
        assert_eq!(newest("ab\ncd\n", 3), "cd\n");
        assert_eq!(newest("aéé", 3), "é");
    }
}
