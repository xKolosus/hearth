//! A website in the Pages tab, through `hyperpane-web`'s `OnlinePage`: it reaches the internet but neither this PC nor
//! the home network, runs in private mode and takes no downloads. Agents' own pages never run here: they are
//! `web_preview`'s, which has no network at all.

use crate::controller::HearthApp;
use crate::links::web_address;
use crate::ui::{RelayUiState, SiteAct};
use crate::web_preview::wanted;
use hyperpane::platform::Ctx;
use hyperpane::widgets::{Id, Key, Ui};
use hyperpane_web::{OnlineEvent, OnlineOptions, OnlinePage};
use std::path::Path;

pub(crate) const TIMER_SITE: usize = 141;

#[derive(Default)]
pub(crate) struct SiteView {
    page: Option<OnlinePage>,
    /// The person asked for a page, so it takes the keyboard once it is there.
    focus: bool,
}

impl SiteView {
    /// Does what was asked and follows the page's place in the window; runs after every layout.
    pub(crate) fn placed(&mut self, ui: &Ui, state: &mut RelayUiState, node: Id, data: &Path, ctx: &Ctx) {
        if !state.site.open {
            self.page = None;
            return;
        }
        if let Some(act) = state.site.act.take() {
            self.focus = act != SiteAct::Stop;
            match (act, &self.page) {
                (SiteAct::Go(address), Some(page)) => page.go(&address),
                (SiteAct::Go(address), None) => {
                    let options = OnlineOptions {
                        data: data.to_path_buf(),
                        timer: TIMER_SITE,
                        dark: state.palette.is_dark(),
                        keys: wanted,
                        bad_site_check: state.config.check_websites,
                    };
                    self.page = Some(OnlinePage::open(ctx, options, &address));
                }
                (SiteAct::Back, Some(page)) => page.back(),
                (SiteAct::Forward, Some(page)) => page.forward(),
                (SiteAct::Reload, Some(page)) => page.reload(),
                (SiteAct::Stop, Some(page)) => page.stop(),
                (_, None) => {}
            }
        }
        if let Some(page) = &self.page {
            page.place(ui, node, ctx, crate::theme::zoom(), state.site_on_screen() && ui.top_overlay().is_none());
        }
    }
}

/// What a key does in a website, as in a browser; `None` for one that is Hearth's.
fn browser_key(key: Key, ctrl: bool, alt: bool) -> Option<SiteAct> {
    match (key, ctrl, alt) {
        (Key::F(5), false, false) | (Key::Letter('R'), true, false) => Some(SiteAct::Reload),
        (Key::Left, false, true) => Some(SiteAct::Back),
        (Key::Right, false, true) => Some(SiteAct::Forward),
        _ => None,
    }
}

impl HearthApp {
    pub(crate) fn site_events(&mut self, ui: &mut Ui, ctx: &Ctx) {
        let events = self.site.page.as_ref().map(OnlinePage::take_events).unwrap_or_default();
        if events.is_empty() || !self.state.site.open {
            return;
        }
        for e in events {
            let s = &mut self.state.site;
            match e {
                OnlineEvent::Address(address) => {
                    // Its first blank page is no address to show.
                    if web_address(&address).is_some() && address != s.address {
                        s.address = address;
                        s.refused = 0;
                    }
                }
                OnlineEvent::Loading(on) => {
                    s.loading = on;
                    if on {
                        s.failed = None;
                    } else {
                        self.give_keyboard(ui);
                    }
                }
                OnlineEvent::Shown(_) => self.give_keyboard(ui),
                OnlineEvent::Failed(why) => {
                    s.failed = Some(why);
                    s.loading = false;
                    self.site.focus = false;
                    // The page is hidden by the next frame.
                    ui.mark_dirty(self.ids.pages.site.page);
                }
                OnlineEvent::CanGo { back, forward } => (s.back, s.forward) = (back, forward),
                OnlineEvent::Refused(_) => s.refused += 1,
                OnlineEvent::Key(Key::Letter('L'), mods) if mods.ctrl && !mods.alt => self.focus_address(ui),
                OnlineEvent::Key(key, mods) => match browser_key(key, mods.ctrl, mods.alt) {
                    Some(act) => self.state.site_act(ui, &self.ids, act),
                    None => ctx.post_key_with(key, mods),
                },
                // A page chooses its title, so only its address says where one is.
                OnlineEvent::Title(_) | OnlineEvent::Closed => {}
            }
        }
        self.state.sync_site(ui, &self.ids);
    }

    /// Never out of the person's hands while they type elsewhere.
    fn give_keyboard(&mut self, ui: &Ui) {
        if self.site.focus && ui.focused.is_none() && self.state.site_on_screen() {
            if let Some(page) = &self.site.page {
                page.focus();
            }
        }
        self.site.focus = false;
    }

    /// The address field with its text selected, ready to be typed over.
    pub(crate) fn focus_address(&mut self, ui: &mut Ui) {
        let field = self.ids.pages.site.field;
        struct NoClipboard;
        impl hyperpane::widgets::Clipboard for NoClipboard {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: &str) {}
        }
        crate::ui::apply_text_field_action(ui, field, "field_select_all", &mut NoClipboard);
        ui.focus(Some(field), true);
    }

    pub(crate) fn open_site(&mut self, ui: &mut Ui, address: &str) {
        self.state.open_site(ui, &self.ids, address);
        self.fit_panels(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_s_own_keys_work_in_a_site_and_the_rest_are_hearth_s() {
        assert_eq!(browser_key(Key::F(5), false, false), Some(SiteAct::Reload));
        assert_eq!(browser_key(Key::Left, false, true), Some(SiteAct::Back));
        assert_eq!(browser_key(Key::Escape, false, false), None);
        assert_eq!(browser_key(Key::Letter('K'), true, false), None);
    }
}
