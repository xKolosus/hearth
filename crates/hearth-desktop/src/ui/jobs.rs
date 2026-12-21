//! The machine's build queue (Anvil) and its build lock in plain words: a job's card, which opens to say who runs it,
//! what it takes and the whole command, and the lock's line. The Inspector and the Claims view draw the same cards.

use super::ask_card::agent_name;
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

/// What an open card says, as (label, value).
fn job_facts(view: &SlotView, holder: &str, now: DateTime<Utc>) -> Vec<(&'static str, String)> {
    let slot = &view.slot;
    let running = slot.state == SlotState::Running;
    let mut facts = vec![("Started by", holder.to_string())];
    if !slot.repo.is_empty() {
        facts.push(("Repo", slot.repo.clone()));
    }
    let end = slot.started_at.zip(slot.expected_secs).map(|(t, secs)| t + chrono::Duration::seconds(secs as i64));
    let when = match (running, end) {
        (true, Some(end)) if end > now => format!("about {} left", format_duration((end - now).num_seconds() as f64)),
        (true, Some(end)) => format!("{} longer than expected", format_duration((now - end).num_seconds() as f64)),
        (true, None) => "no estimate yet".to_string(),
        _ => match (&view.deferred, view.position) {
            (Some(d), _) => format!("waits for the night, from {}", d.opens_at),
            (None, Some(n)) => format!("number {n} in line"),
            _ => "in line".to_string(),
        },
    };
    facts.push((if running { "Time" } else { "Queue" }, when));
    let w = slot.weight;
    let takes = if w.exclusive {
        "the whole machine".to_string()
    } else {
        format!("{} core{}, {:.1} GB", w.cores, if w.cores == 1 { "" } else { "s" }, w.ram_mb as f64 / 1024.0)
    };
    facts.push(("Takes", takes));
    facts
}

impl RelayUiState {
    pub fn toggle_job(&mut self, ui: &mut Ui, ids: &mut Ids, job: u64) {
        if !self.open_jobs.remove(&job) {
            self.open_jobs.insert(job);
        }
        if self.view == ViewMode::Claims {
            self.refresh_claims_view(ui, ids);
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
        let held = (now - since).num_seconds().max(0);
        ui.text(top, Label::new(&format_duration(held as f64), f.tab, TEXT_SECONDARY, p.muted), Style::new());
        ui.custom(
            top,
            Rc::new(move |c: &mut dyn Canvas, r: Rect| draw_chevron(c, r, open, p.muted)),
            Style::new().size(12.0, 12.0),
        );

        let command = slot.command.trim();
        if open {
            let session = self.snapshot.all_sessions.iter().find(|s| slot.holder.eq_ignore_ascii_case(&s.id));
            let holder = session.map_or_else(|| slot.holder.clone(), |s| s.display_title());
            let facts = job_facts(view, &holder, now);
            if text_w < 500.0 {
                facts.iter().for_each(|(label, value)| fact_row(ui, card, label, value, p.body, &p));
            } else {
                let line = facts.iter().map(|(label, value)| format!("{label}: {value}")).collect::<Vec<_>>().join("  ·  ");
                ui.text(
                    card,
                    Label::new(&line, f.sans, TEXT_SECONDARY, p.body).ellipsis(Ellipsis::End),
                    Style::new().w(Len::Fill(1.0)),
                );
            }
            if !command.is_empty() {
                let text = Paragraph::new(command, f.tab, TEXT_SECONDARY, p.body).leading(leading(f.tab, LINE_PROSE));
                let h = para_height(&text, text_w - 32.0).ceil() + 2.0;
                let frame = ui.column(
                    card,
                    Style::new()
                        .w(Len::Fill(1.0))
                        .h(Len::Px(h + 12.0))
                        .pad(8.0, 6.0, 8.0, 6.0)
                        .radius(RADII.badge)
                        .fill(p.code_bg),
                );
                ui.paragraph(frame, text, Style::new().w(Len::Fill(1.0)).h(Len::Px(h)));
            }
        } else if !command.is_empty() {
            ui.text(
                card,
                Label::new(&plain_command(command), f.tab, TEXT_SECONDARY, p.muted).ellipsis(Ellipsis::End),
                Style::new().w(Len::Fill(1.0)),
            );
        }
        let own = self.selected_session().is_some_and(|s| slot.holder.eq_ignore_ascii_case(&s.id));
        ids.set_context_target(
            card,
            ContextMenuTarget::InspectorTask {
                name: format!("{} #{}", job_name(slot), slot.id),
                path: None,
                command: (!command.is_empty()).then(|| command.to_string()),
                anvil_slot_id: Some(slot.id),
                is_foreign_holder: !own,
                holder: slot.holder.clone(),
            },
        );
    }

    /// The jobs that run or wait, without the entry serve keeps for the lock file: the lock has its own line.
    pub(super) fn live_jobs(&self) -> Vec<&SlotView> {
        let all = self.anvil_status.iter().flat_map(|s| &s.slots);
        all.filter(|v| is_live_job(&v.slot)).collect()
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
                let held = format!("{who} · {}", format_ago(Some(lock.acquired_at), now));
                fact_row(ui, body, "Build lock", &held, p.amber, &p);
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
                0 => fact_row(ui, body, "Mail for this session", "none waiting", p.muted, &p),
                n => fact_row(ui, body, "Mail for this session", &format!("{n} unread"), p.ink, &p),
            }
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
    matches!(slot.state, SlotState::Running | SlotState::Queued) && !slot.holder.ends_with(LOCK_FILE_SUFFIX)
}

/// Claims do not lapse, so one from an earlier day is more likely forgotten than meant.
pub(super) fn is_old_claim(c: &hearth_core::Claim, now: DateTime<Utc>) -> bool {
    now - c.created_at > chrono::Duration::days(1)
}

/// A muted label with its value at the right edge.
fn fact_row(ui: &mut Ui, parent: Id, label: &str, value: &str, ink: Color, p: &Palette) {
    let f = fonts();
    let row = ui.row(parent, Style::new().w(Len::Fill(1.0)).gap(10.0).cross(Align::Center));
    ui.text(row, Label::new(label, f.sans, TEXT_SECONDARY, p.muted), Style::new());
    ui.text(
        row,
        Label::new(value, f.sans_med, TEXT_SECONDARY, ink).align(Align::End).ellipsis(Ellipsis::End),
        Style::new().w(Len::Fill(1.0)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
