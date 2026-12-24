//! The machine's build queue (Anvil) and its build lock in plain words: a job's card, which opens to say who runs it,
//! what it takes and the whole command, and the lock's line. The Inspector
//! shows a session's own jobs so; all of them are on Anvil's page (`anvil_page.rs`).

use super::ask_card::agent_name;
use super::anvil_page::JOBS_STEP;
use super::team_icons::draw_chevron;
use super::*;
use hearth_core::anvil::{JobKind, Slot, SlotState};
use hearth_core::serve::SlotView;
use hearth_core::BuildLock;

/// serve's name for whoever holds the machine's lock file: "<who> (build.lock)" (hearth-core's serve/external_lock.rs).
const LOCK_FILE_SUFFIX: &str = " (build.lock)";
/// Shells that only start the thing that runs, and their switches before it.
const SHELLS: [&str; 6] = ["bash", "sh", "cmd", "powershell", "pwsh", "env"];
const SHELL_SWITCHES: [&str; 9] =
    ["-c", "-lc", "/c", "-file", "-command", "-noprofile", "-noninteractive", "-executionpolicy", "bypass"];

/// Who holds the lock, without serve's note of where it read that.
pub(super) fn lock_owner(lock: &BuildLock) -> &str {
    let who = if lock.holder.trim().is_empty() { &lock.repo } else { &lock.holder };
    who.strip_suffix(LOCK_FILE_SUFFIX).unwrap_or(who)
}

/// `command` as a person would say it: no shell in front, no folders. The whole of it is one click away.
pub(super) fn plain_command(command: &str) -> String {
    let command = command.trim();
    if command.is_empty() {
        return String::new();
    }
    // A program's own path may hold spaces ("C:/Program Files/Git/bin/bash.exe"): it ends at ".exe".
    let drive = |w: &str| w.as_bytes().get(1) == Some(&b':');
    let exe_end = command
        .to_ascii_lowercase()
        .find(".exe")
        .map(|i| i + 4)
        .filter(|&end| drive(command) && command[end..].chars().next().is_none_or(char::is_whitespace));
    let end = exe_end.unwrap_or_else(|| command.find(char::is_whitespace).unwrap_or(command.len()));
    let (program, rest) = command.split_at(end);
    let name = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_string();
    let program = name(program);
    let program = program.strip_suffix(".exe").unwrap_or(&program);

    let mut words = rest.split_whitespace().peekable();
    let mut out = Vec::new();
    if SHELLS.contains(&program.to_ascii_lowercase().as_str()) && words.peek().is_some() {
        while words.next_if(|w| SHELL_SWITCHES.contains(&w.to_ascii_lowercase().as_str())).is_some() {}
    } else {
        out.push(program.to_string());
    }
    let is_path = |w: &str| (drive(w) && w.len() > 3) || (w.starts_with('/') && w[1..].contains('/'));
    out.extend(words.map(|w| if is_path(w) { name(w) } else { w.to_string() }));
    out.join(" ")
}

/// Words that say what `job_title` says already, or nothing.
const FILLER: [&str; 10] = ["cargo", "test", "tests", "build", "run", "exec", "npm", "pnpm", "yarn", "python"];
/// Options whose next word is their value.
const TAKES_VALUE: [&str; 9] =
    ["-j", "--jobs", "--target-dir", "--manifest-path", "--features", "--profile", "--target", "-C", "--log"];

/// What `command` works on, in a few words: its packages if it names them, else what is left without options and logs.
pub(super) fn short_command(command: &str) -> String {
    let plain = plain_command(command);
    let words: Vec<&str> = plain.split_whitespace().map(|w| w.trim_matches(['"', '\''])).filter(|w| !w.is_empty()).collect();
    // What follows " -- " is for the program, not a package.
    let own = words.split(|w| *w == "--").next().unwrap_or_default();
    let mut packages: Vec<&str> = Vec::new();
    for (i, word) in own.iter().enumerate() {
        match word.split_once('=') {
            Some(("--package" | "--bin" | "--test", name)) => packages.push(name),
            None if matches!(*word, "-p" | "--package" | "--bin" | "--test") => packages.extend(own.get(i + 1)),
            _ => {}
        }
    }
    packages.dedup();
    if !packages.is_empty() {
        return packages.join(", ");
    }
    if own.iter().any(|w| matches!(*w, "--workspace" | "--all")) {
        return "the whole project".to_string();
    }
    let mut left = Vec::new();
    let mut words = own.iter();
    while let Some(word) = words.next() {
        if TAKES_VALUE.contains(word) {
            words.next();
        } else if !word.starts_with('-') && !word.contains(".log") && !FILLER.contains(&word.to_ascii_lowercase().as_str()) {
            let script = [".sh", ".ps1", ".py", ".cmd", ".bat"].iter().find_map(|end| word.strip_suffix(end));
            left.push(script.unwrap_or(word));
        }
    }
    left.truncate(4);
    left.join(" ")
}

fn job_name(slot: &Slot) -> &'static str {
    match (slot.kind, slot.state == SlotState::Running) {
        (JobKind::Build, true) => "Building",
        (JobKind::Test, true) => "Running tests",
        (JobKind::Bench, true) => "Measuring",
        (JobKind::Scan, true) => "Scanning",
        (JobKind::Other, true) => "Running",
        (JobKind::Build, false) => "Build, waiting",
        (JobKind::Test, false) => "Tests, waiting",
        (JobKind::Bench, false) => "Measurement, waiting",
        (JobKind::Scan, false) => "Scan, waiting",
        (JobKind::Other, false) => "Job, waiting",
    }
}

/// How far a job is, by how long jobs like it took: the part done (over 1 once it takes longer) and it in words.
/// Whole minutes: it is an estimate, and it should not look like more.
pub(super) fn progress(started: DateTime<Utc>, expected_secs: u32, now: DateTime<Utc>) -> (f32, String) {
    let run = (now - started).num_seconds().max(0);
    let expected = i64::from(expected_secs.max(1));
    let minutes = |secs: i64| if secs < 3600 { format!("{}m", secs / 60) } else { format_duration(secs as f64) };
    let words = match expected - run {
        left if left > 60 => format!("about {} left", minutes(left + 59)),
        left if left > 0 => "under a minute left".to_string(),
        over if over > -60 => "a bit longer than usual".to_string(),
        over => format!("{} longer than usual", minutes(-over)),
    };
    (run as f32 / expected as f32, words)
}

/// Whether `slot` is a job of session `s`: the session it says asked for it, else the name it was given. The same
/// project is not enough, since several agents work in one.
pub(super) fn is_job_of(s: &SessionRecord, slot: &Slot) -> bool {
    if let Some(id) = &slot.session {
        return id == &s.id;
    }
    let h = slot.holder.as_str();
    let live_name = s.live.as_ref().and_then(|l| l.name.as_deref());
    !h.is_empty()
        && (h.eq_ignore_ascii_case(&s.id)
            || h.eq_ignore_ascii_case(&s.display_title())
            || live_name.is_some_and(|n| h.eq_ignore_ascii_case(n))
            || (h.len() >= 8 && s.id.starts_with(h)))
}

/// What an open card says, as (label, value).
fn job_facts(view: &SlotView, holder: &str) -> Vec<(&'static str, String)> {
    let slot = &view.slot;
    let running = slot.state == SlotState::Running;
    let mut facts = vec![("Started by", holder.to_string())];
    if !slot.repo.is_empty() {
        facts.push(("Repo", slot.repo.clone()));
    }
    let when = match (running, slot.expected_secs) {
        (true, Some(secs)) => format!("about {}", format_duration(secs as f64)),
        (true, None) => "not known yet".to_string(),
        _ => match (&view.deferred, view.position) {
            (Some(d), _) => format!("waits for the night, from {}", d.opens_at),
            (None, Some(n)) => match &view.waits_for {
                Some(why) => format!("first in line, {why}"),
                None => format!("number {n} in line"),
            },
            _ => "in line".to_string(),
        },
    };
    facts.push((if running { "Usually takes" } else { "Queue" }, when));
    let w = slot.weight;
    let takes = if w.exclusive {
        "the whole machine".to_string()
    } else {
        format!("{} core{}, {:.1} GB", w.cores, if w.cores == 1 { "" } else { "s" }, w.ram_mb as f64 / 1024.0)
    };
    facts.push(("Takes", takes));
    facts
}

/// What of a job shows and can change while it stands in a list; its times move on by themselves.
pub(super) type JobKey = (u64, SlotState, Option<usize>, Option<String>, bool);

pub(super) fn job_key(v: &SlotView) -> JobKey {
    (v.slot.id, v.slot.state, v.position, v.waits_for.clone(), v.deferred.is_some())
}

impl RelayUiState {
    /// The session a job is of, when it says so.
    pub(super) fn job_session(&self, slot: &Slot) -> Option<&SessionRecord> {
        self.snapshot.all_sessions.iter().find(|s| match &slot.session {
            Some(id) => id == &s.id,
            None => slot.holder.eq_ignore_ascii_case(&s.id),
        })
    }

    /// Who started a job, in words.
    pub(super) fn job_starter(&self, slot: &Slot) -> String {
        self.job_session(slot).map_or_else(|| slot.holder.clone(), |s| s.display_title())
    }

    /// The next page of the waiting jobs, under those that show.
    pub fn show_more_jobs(&mut self, ui: &mut Ui, ids: &mut Ids) {
        self.jobs_shown += JOBS_STEP;
        self.refresh_anvil_view(ui, ids);
        ui.damage_all();
    }

    /// What the Inspector shows of the build queue, the lock and the unread messages: it is drawn again only when
    /// this changes, not for every job of every other session.
    pub fn inspector_queue_key(&self) -> String {
        let selected = self.selected_session_id.as_deref();
        let near: Vec<&SessionRecord> =
            self.snapshot.all_sessions.iter().filter(|s| s.is_subagent || Some(s.id.as_str()) == selected).collect();
        let jobs: Vec<JobKey> =
            self.live_jobs().into_iter().filter(|v| near.iter().any(|s| is_job_of(s, &v.slot))).map(job_key).collect();
        let lock = self.snapshot.build_lock.as_ref().map(|l| (&l.holder, &l.command, l.acquired_at));
        format!("{jobs:?} {lock:?} {} {}", self.unread_here(), self.anvil_status.is_some())
    }

    pub fn toggle_job(&mut self, ui: &mut Ui, ids: &mut Ids, job: u64) {
        if !self.open_jobs.remove(&job) {
            self.open_jobs.insert(job);
        }
        if self.view == ViewMode::Anvil {
            self.refresh_anvil_view(ui, ids);
        } else {
            self.render_bg_tasks_list(ui, ids, Utc::now());
        }
        ui.damage_all();
    }

    /// One job of the queue. `text_w` is the room for its command when open.
    pub(super) fn render_job(&self, ui: &mut Ui, ids: &mut Ids, parent: Id, view: &SlotView, text_w: f32, now: DateTime<Utc>) {
        let (p, f) = (self.palette, fonts());
        let slot = &view.slot;
        let open = self.open_jobs.contains(&slot.id);
        let ink = if slot.state == SlotState::Running { p.green } else { p.amber };
        let card = ui.column(
            parent,
            Style::new()
                .w(Len::Fill(1.0))
                .radius(RADII.control)
                .fill(p.surface)
                .border(1.0, p.line)
                .pad(8.0, 6.0, 8.0, 6.0)
                .gap(3.0)
                .clickable(),
        );
        let hint = if open { "hide the details" } else { "show the details" };
        ui.set_name(card, &format!("{} #{}: {hint}", job_name(slot), slot.id));
        ids.job_cards.push((card, slot.id, parent));

        let top = ui.row(card, Style::new().w(Len::Fill(1.0)).cross(Align::Center).gap(6.0));
        ui.column(top, Style::new().size(6.0, 6.0).radius(3.0).fill(ink));
        ui.text(
            top,
            Label::new(job_name(slot), f.sans_med, TEXT_UI, p.ink).ellipsis(Ellipsis::End),
            Style::new().w(Len::Fill(1.0)),
        );
        let since = slot.started_at.unwrap_or(slot.created_at);
        let held = move |now| super::plan_card::elapsed(Some(since), now);
        let clock = ui.text(top, Label::new(&held(now), f.tab, TEXT_SECONDARY, p.muted), Style::new());
        clocks::keep(clock, now, held);
        ui.custom(
            top,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, open, p.muted)),
            Style::new().size(12.0, 12.0),
        );

        if let (SlotState::Running, Some(started), Some(expected)) = (slot.state, slot.started_at, slot.expected_secs) {
            job_progress(ui, card, started, expected, now, &p);
        }

        let command = slot.command.trim();
        if open {
            for (label, value) in &job_facts(view, &self.job_starter(slot)) {
                fact_row(ui, card, label, value, p.body, &p);
            }
            command_box(ui, card, command, text_w - 16.0, &p);
        } else if !command.is_empty() {
            let (what, face) = slot.name.as_ref().map_or_else(|| (plain_command(command), f.tab), |n| (n.clone(), f.sans));
            ui.text(
                card,
                Label::new(&what, face, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
        }
        ids.set_context_target(card, self.job_target(slot, job_name(slot)));
    }

    /// What a right click on a job offers.
    pub(super) fn job_target(&self, slot: &Slot, name: &str) -> ContextMenuTarget {
        let command = slot.command.trim();
        ContextMenuTarget::InspectorTask {
            name: format!("{name} #{}", slot.id),
            path: None,
            command: (!command.is_empty()).then(|| command.to_string()),
            anvil_slot_id: slot.state.is_live().then_some(slot.id),
            is_foreign_holder: !self.selected_session().is_some_and(|s| is_job_of(s, slot)),
            holder: slot.holder.clone(),
        }
    }

    /// Unread mail of the selected session.
    fn unread_here(&self) -> u32 {
        let (Some(s), Some(status)) = (self.selected_session(), &self.anvil_status) else { return 0 };
        status.unread.iter().filter(|(to, _)| to.eq_ignore_ascii_case(&s.id)).map(|(_, n)| n).sum()
    }

    /// The Inspector's Coordination body: the lock, this session's mail, and who claimed what in this repo.
    pub(super) fn render_coordination(&self, ui: &mut Ui, ids: &Ids, repo: Option<&str>, now: DateTime<Utc>) {
        let (p, f) = (self.palette, fonts());
        let body = ids.aux_coord_body;
        match &self.snapshot.build_lock {
            Some(lock) => {
                let who = lock_owner(lock);
                ui.set_text(ids.aux_lock_badge, &format!("locked · {}", truncate_clean(who, 16)));
                ui.set_color(ids.aux_lock_badge, p.amber);
                let (who, taken) = (who.to_string(), Some(lock.acquired_at));
                let held = move |now| format!("{who} · {}", format_ago(taken, now));
                let value = fact_row(ui, body, "Build lock", &held(now), p.amber, &p);
                clocks::keep(value, now, held);
                let what = plain_command(&lock.command);
                if !what.is_empty() {
                    ui.text(
                        body,
                        Label::new(&what, f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                        Style::new().w(Len::Fill(1.0)),
                    );
                }
            }
            None => {
                ui.set_text(ids.aux_lock_badge, "lock free");
                ui.set_color(ids.aux_lock_badge, p.green);
                fact_row(ui, body, "Build lock", "free", p.green, &p);
            }
        }
        if self.anvil_status.is_some() {
            match self.unread_here() {
                0 => fact_row(ui, body, "Agent chat", "nothing unread", p.muted, &p),
                n => fact_row(ui, body, "Agent chat", &format!("{n} unread"), p.ink, &p),
            };
        }

        let here = |r: &str| repo.is_none_or(|want| r.eq_ignore_ascii_case(want));
        let overlaps = self.snapshot.overlaps.iter().filter(|o| here(&o.repo)).count();
        if overlaps > 0 {
            let text = if overlaps == 1 { "1 claim overlaps another".to_string() } else { format!("{overlaps} claims overlap") };
            ui.text(
                body,
                Label::new(&text, f.sans_med, TEXT_SECONDARY, p.red).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)).pad(7.0, 4.0, 7.0, 4.0).radius(RADII.badge).fill(p.red_bg),
            );
        }
        let claims = self.snapshot.claims.iter().filter(|c| here(&c.repo));
        let (old, fresh): (Vec<_>, Vec<_>) = claims.partition(|c| is_old_claim(c, now));
        let count = match (fresh.len(), old.len()) {
            (0, 0) => "none".to_string(),
            (n, 0) => n.to_string(),
            (0, n) => format!("{n}, over a day old"),
            (n, o) => format!("{n}, and {o} over a day old"),
        };
        fact_row(ui, body, "Claimed areas", &count, if fresh.is_empty() { p.muted } else { p.ink }, &p);
        for c in fresh.iter().take(4) {
            let row = ui.row(
                body,
                Style::new()
                    .w(Len::Fill(1.0))
                    .pad(6.0, 4.0, 6.0, 4.0)
                    .gap(6.0)
                    .cross(Align::Center)
                    .radius(RADII.badge)
                    .fill(p.surface),
            );
            // The provider is its mark; its hue stays in the mark.
            let prov = c.provider;
            ui.custom(
                row,
                Rc::new(move |cv: &mut dyn Canvas, r: Rect| draw_provider_logo(cv, r, prov)),
                Style::new().size(13.0, 13.0),
            );
            ui.set_name(row, agent_name(prov));
            ui.text(
                row,
                Label::new(&c.area, f.tab, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::Middle),
                Style::new().w(Len::Fill(1.0)),
            );
        }
    }
}

/// A job that runs or waits, and not the entry serve keeps for the lock file.
pub(super) fn is_live_job(slot: &Slot) -> bool {
    slot.state.is_live() && !is_lock_file(slot)
}

/// The entry serve keeps while someone holds the machine's lock file.
pub(super) fn is_lock_file(slot: &Slot) -> bool {
    lock_name(slot).is_some()
}

/// Who holds the lock file, when `slot` is its entry.
pub(super) fn lock_name(slot: &Slot) -> Option<&str> {
    slot.holder.strip_suffix(LOCK_FILE_SUFFIX)
}

/// The whole command of a job, wrapped in a box `w` wide.
pub(super) fn command_box(ui: &mut Ui, parent: Id, command: &str, w: f32, p: &Palette) {
    if command.is_empty() {
        return;
    }
    let f = fonts();
    let text = Paragraph::new(command, f.tab, TEXT_SECONDARY, p.body).leading(leading(f.tab, LINE_PROSE));
    let h = para_height(&text, w - 16.0).ceil() + 2.0;
    let frame = ui.column(
        parent,
        Style::new().w(Len::Fill(1.0)).h(Len::Px(h + 12.0)).pad(8.0, 6.0, 8.0, 6.0).radius(RADII.badge).fill(p.code_bg),
    );
    ui.paragraph(frame, text, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
}

/// Claims do not lapse, so one from an earlier day is more likely forgotten than meant.
pub(super) fn is_old_claim(c: &hearth_core::Claim, now: DateTime<Utc>) -> bool {
    now - c.created_at > chrono::Duration::days(1)
}

/// The bar of a running job and what it stands for. It is full once the job takes longer than usual, and amber.
fn job_progress(ui: &mut Ui, card: Id, started: DateTime<Utc>, expected: u32, now: DateTime<Utc>, p: &Palette) {
    let f = fonts();
    let row = ui.row(card, Style::new().w(Len::Fill(1.0)).h(Len::Px(16.0)).cross(Align::Center).gap(10.0));
    let (bar, late, track) = (p.green, p.amber, p.surface_alt);
    let gauge = ui.custom(
        row,
        Rc::new(move |c: &mut dyn Canvas, r: Rect| {
            let part = progress(started, expected, Utc::now()).0;
            super::team_icons::draw_gauge(c, r, part.min(1.0), if part > 1.0 { late } else { bar }, track);
        }),
        Style::new().w(Len::Fill(1.0)).h(Len::Px(4.0)),
    );
    // A step of a 300th is about a pixel: nothing is painted for less.
    clocks::repaint(gauge, now, move |now| ((progress(started, expected, now).0.min(1.01) * 300.0) as u32).to_string());
    let words = move |now| progress(started, expected, now).1;
    let label = ui.text(row, Label::new(&words(now), f.sans, TEXT_SECONDARY, p.muted), Style::new());
    clocks::keep(label, now, words);
}

/// A muted label with its value at the right edge; returns the value.
fn fact_row(ui: &mut Ui, parent: Id, label: &str, value: &str, ink: Color, p: &Palette) -> Id {
    let f = fonts();
    let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::Center));
    ui.text(row, Label::new(label, f.sans, TEXT_SECONDARY, p.muted), Style::new());
    ui.text(
        row,
        Label::new(value, f.sans_med, TEXT_SECONDARY, ink).align(Align::End).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_without_a_name_says_what_it_works_on() {
        for (raw, short) in [
            ("cargo test -p hearth-core --lib -- git:: runner", "hearth-core"),
            ("cargo test -p hearth-core -p hearth-tui --target-dir D:/x/target", "hearth-core, hearth-tui"),
            ("cargo build --release --package=hearth-desktop", "hearth-desktop"),
            ("bash C:/s/cargo-in.sh D:/code/hearth D:/logs/a.log test --workspace", "the whole project"),
            ("powershell -NoProfile -File D:\\tools\\install2.ps1 -j 4", "install2"),
            ("npm run lint", "lint"),
            ("cargo build", ""),
        ] {
            assert_eq!(short_command(raw), short, "{raw}");
        }
    }

    #[test]
    fn a_command_loses_its_shell_and_its_folders() {
        for (raw, plain) in [
            ("cargo test -p hearth-desktop", "cargo test -p hearth-desktop"),
            (
                "C:/Program Files/Git/bin/bash.exe C:/Users/x/cargo-in.sh D:/code/hearth D:/logs/a.log test --workspace",
                "cargo-in.sh hearth a.log test --workspace",
            ),
            ("powershell.exe -NoProfile -ExecutionPolicy Bypass -File D:\\tools\\install2.ps1", "install2.ps1"),
            ("D:\\tools\\cargo\\bin\\cargo.exe build --release", "cargo build --release"),
            ("bash -c /usr/local/bin/go test ./...", "go test ./..."),
            ("bash", "bash"),
            ("", ""),
        ] {
            assert_eq!(plain_command(raw), plain, "{raw}");
        }
    }
}
