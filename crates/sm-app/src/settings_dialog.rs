use std::sync::Arc;

use desktop_look::theme::{ControlStyle, control_style};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::group_box::{GroupBox, GroupBoxVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IndexPath, MacControls, Sizable, StyledExt, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{Role, edge_scrolled, line_over, lined, ordered};
use sm_core::ai::{SERVICES, service_of};
use sm_core::l10n::tr;
use sm_core::t;
use sm_engine::{Appearance, Backdrop, Density, Settings, Vault};

use crate::MailWindow;
use crate::account_pages::{AccountPage, AccountPages};
use crate::profile_view::{self, Ask};

const APPEARANCES: [(Appearance, &str); 3] = [
    (Appearance::System, "settings.theme.system"),
    (Appearance::Light, "settings.theme.light"),
    (Appearance::Dark, "settings.theme.dark"),
];
const PAGES: [(&str, IconName); 5] = [
    ("settings.page.appearance", IconName::Palette),
    ("settings.page.mail", IconName::MailOpen),
    ("settings.page.calendar", IconName::Calendar),
    ("settings.page.ai", IconName::Sparkles),
    ("settings.page.profile", IconName::UserCog),
];
// After PAGES; the rail shows them first.
const ACCOUNT_PAGES: [(AccountPage, &str, IconName); 6] = [
    (AccountPage::Account, "settings.page.account", IconName::Mail),
    (AccountPage::Shared, "settings.page.shared", IconName::Users),
    (AccountPage::AutoReply, "auto_reply.title", IconName::Reply),
    (AccountPage::Signatures, "signatures.title", IconName::Signature),
    (AccountPage::Categories, "categories.title", IconName::Tag),
    (AccountPage::Storage, "settings.page.storage", IconName::HardDrive),
];
const TEXT_SCALES: [(u32, &str); 4] = [
    (90, "settings.text_size.smaller"),
    (100, "settings.text_size.normal"),
    (115, "settings.text_size.larger"),
    (130, "settings.text_size.largest"),
];
const DENSITIES: [(Density, &str); 3] = [
    (Density::Compact, "settings.density.compact"),
    (Density::Normal, "settings.density.normal"),
    (Density::Roomy, "settings.density.roomy"),
];
const FIRST_DAYS: [(u8, &str); 3] =
    [(0, "settings.first_day.monday"), (6, "settings.first_day.sunday"), (5, "settings.first_day.saturday")];
const WORK_HOURS: [(u32, u32); 5] = [(7, 15), (8, 16), (8, 17), (9, 17), (9, 18)];
const WIDTH: f32 = 860.;
const BODY_HEIGHT: f32 = 480.;
const HEIGHT: f32 = BODY_HEIGHT + 56.;

// GNOME applies changes instantly, no buttons.
fn instant() -> bool {
    dialog_window::separate() && control_style() == Some(ControlStyle::Adwaita)
}

fn group(title: String, content: impl IntoElement) -> GroupBox {
    GroupBox::new().outline().title(title).child(content)
}

impl MailWindow {
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(self.selected.0, window, cx);
    }

    pub fn open_account_page(
        &mut self,
        account: usize,
        page: AccountPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = ACCOUNT_PAGES.iter().position(|(known, ..)| *known == page).unwrap_or(0);
        self.settings_page = PAGES.len() + at;
        self.show_settings(account, window, cx);
    }

    fn show_settings(&mut self, account: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mail = cx.weak_entity();
        let account = self.accounts.get(account).map(|account| account.address.clone());
        let last = PAGES.len() + account.as_ref().map_or(0, |_| ACCOUNT_PAGES.len()) - 1;
        let (settings, page, vault) = (self.settings.clone(), self.settings_page.min(last), self.vault.clone());
        let folder: SharedString = self.profile.dir().display().to_string().into();
        let sent = crate::ai::log(self);
        let build = move |owner: Option<Main>, window: &mut Window, cx: &mut App| {
            let account = account.map(|address| cx.new(|cx| AccountPages::new(mail.clone(), address, cx)));
            cx.new(|cx| SettingsDialog::new(mail, owner, settings, (page, account), folder, vault, sent, window, cx))
        };
        if dialog_window::separate() {
            let size = size(px(WIDTH), px(HEIGHT + 76.));
            let opened = move |main, window: &mut Window, cx: &mut App| (build(Some(main), window, cx), None);
            return match instant() {
                true => dialog_window::open_headed(t!("settings.title"), size, window, cx, opened),
                false => dialog_window::open(t!("settings.title"), size, window, cx, opened),
            };
        }
        let view = build(None, window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let changed = view.read(cx).draft != view.read(cx).saved;
            dialog
                .title(t!("settings.title"))
                .width(px(WIDTH))
                .overlay_closable(false)
                .child(view.clone())
                .footer(buttons(&view, changed))
        });
    }
}

pub struct SettingsDialog {
    mail: WeakEntity<MailWindow>,
    owner: Option<Main>,
    draft: Settings,
    saved: Settings,
    page: usize,
    account: Option<Entity<AccountPages>>,
    seconds: Entity<InputState>,
    days: Entity<InputState>,
    folder: SharedString,
    vault: Arc<Vault>,
    zone: Entity<SelectState<SearchableVec<String>>>,
    language: Entity<SelectState<SearchableVec<String>>>,
    downloading: bool,
    // Why the dictionary couldn't be downloaded.
    dictionary_problem: Option<String>,
    // The directory's address, base, user and password.
    ldap: [Entity<InputState>; 4],
    // Typed, to go into the vault on apply.
    ldap_password: Option<String>,
    // The model server's address, model and key.
    ai: [Entity<InputState>; 3],
    ai_key: Option<String>,
    // The service chosen, and the models its server lists.
    ai_service: Entity<SelectState<SearchableVec<String>>>,
    ai_model: Entity<SelectState<SearchableVec<String>>>,
    ai_models: Vec<String>,
    // Why the server listed no models.
    ai_problem: Option<String>,
    // What went to the model server, and the request opened.
    sent: Vec<sm_core::ai::Sent>,
    // How much the wide and the narrow rail cover the desktop.
    backdrops: [Entity<SliderState>; 2],
    _watch: Vec<Subscription>,
}

// The wide or the narrow rail's backdrop.
fn backdrop(settings: &mut Settings, wide: bool) -> &mut Backdrop {
    match wide {
        true => &mut settings.rail_backdrop,
        false => &mut settings.narrow_rail_backdrop,
    }
}

// A list of senders, with a button to forget them all.
fn forgettable(
    id: &str,
    label: &str,
    list: &[String],
    cx: &Context<SettingsDialog>,
    field: fn(&mut Settings) -> &mut Vec<String>,
) -> Option<Div> {
    (!list.is_empty()).then(|| {
        h_flex()
            .gap_2()
            .text_xs()
            .child(div().flex_1().whitespace_normal().child(format!("{label}: {}", list.join(", "))))
            .child(
                crate::ribbon::sized(SharedString::from(format!("forget-{id}")))
                    .outline()
                    .small()
                    .label(t!("settings.forget"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        field(&mut this.draft).clear();
                        cx.notify();
                    })),
            )
    })
}

impl SettingsDialog {
    #[allow(clippy::too_many_arguments)]
    fn new(
        mail: WeakEntity<MailWindow>,
        owner: Option<Main>,
        settings: Settings,
        (page, account): (usize, Option<Entity<AccountPages>>),
        folder: SharedString,
        vault: Arc<Vault>,
        sent: Vec<sm_core::ai::Sent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let seconds = cx.new(|cx| {
            InputState::new(window, cx).default_value(settings.read_after.to_string()).step(1.).min(0.).max(60.)
        });
        let watch = cx.subscribe(&seconds, |this: &mut Self, input, event: &InputEvent, cx| {
            let typed = input.read(cx).value().trim().parse::<u32>().ok();
            if let (InputEvent::Change, Some(seconds)) = (event, typed) {
                this.draft.read_after = seconds.min(60);
                cx.notify();
            }
        });
        let days = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(settings.empty_after.max(30).to_string())
                .step(1.)
                .min(1.)
                .max(365.)
        });
        let watch_days = cx.subscribe(&days, |this: &mut Self, input, event: &InputEvent, cx| {
            let typed = input.read(cx).value().trim().parse::<u32>().ok().filter(|days| *days > 0);
            if let (InputEvent::Change, Some(days), true) = (event, typed, this.draft.empty_after > 0) {
                this.draft.empty_after = days.min(365);
                cx.notify();
            }
        });
        let no_zone = t!("settings.zone.none");
        let zones: Vec<String> =
            std::iter::once(no_zone.clone()).chain(sm_core::dates::zones().map(str::to_string)).collect();
        let chosen =
            settings.second_zone.as_ref().and_then(|zone| zones.iter().position(|name| name == zone)).unwrap_or(0);
        let zone = cx.new(|cx| {
            SelectState::new(SearchableVec::new(zones), Some(IndexPath::new(chosen)), window, cx).searchable(true)
        });
        let watch_zone =
            cx.subscribe(&zone, move |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(zone)) = event else { return };
                this.draft.second_zone = (*zone != no_zone).then(|| zone.clone());
                cx.notify();
            });
        let languages = sm_core::l10n::languages();
        // "Deutsch (German)", so either name finds it.
        let names: Vec<String> = std::iter::once(t!("settings.language.system"))
            .chain(languages.iter().map(|language| match language.native == language.name {
                true => language.native.clone(),
                false => format!("{} ({})", language.native, language.name),
            }))
            .collect();
        let chosen =
            settings.language.as_ref().and_then(|tag| languages.iter().position(|language| language.tag == *tag));
        let language = cx.new(|cx| {
            let chosen = Some(IndexPath::new(chosen.map_or(0, |at| at + 1)));
            SelectState::new(SearchableVec::new(names.clone()), chosen, window, cx).searchable(true)
        });
        let watch_language =
            cx.subscribe(&language, move |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, cx| {
                let SelectEvent::Confirm(Some(name)) = event else { return };
                let at = names.iter().position(|each| each == name).unwrap_or(0);
                this.draft.language = at.checked_sub(1).map(|at| sm_core::l10n::languages()[at].tag.clone());
                cx.notify();
            });
        let directory = settings.directory.clone().unwrap_or_default();
        let ldap = [
            (directory.url, "ldaps://ldap.example.com"),
            (directory.base, "dc=example,dc=com"),
            (directory.user, "cn=reader,dc=example,dc=com"),
            (String::new(), ""),
        ]
        .map(|(value, hint)| cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint)));
        ldap[3].update(cx, |input, cx| input.set_masked(true, window, cx));
        let mut _watch = vec![watch, watch_days, watch_zone, watch_language];
        for (at, input) in ldap.iter().enumerate() {
            _watch.push(cx.subscribe(input, move |this: &mut Self, input, event: &InputEvent, cx| {
                let InputEvent::Change = event else { return };
                let typed = input.read(cx).value().trim().to_string();
                if at == 3 {
                    this.ldap_password = Some(typed);
                    return;
                }
                let mut directory = this.draft.directory.clone().unwrap_or_default();
                *[&mut directory.url, &mut directory.base, &mut directory.user][at] = typed;
                this.draft.directory = Some(directory).filter(|directory| !directory.url.is_empty());
                cx.notify();
            }));
        }
        let key_hint = match vault.get(sm_engine::AI_SECRET) {
            Some(_) => t!("settings.ai.key_saved"),
            None => t!("settings.ai.key_paste"),
        };
        let ai = [
            (settings.ai.endpoint.clone(), "https://ai.example.com/v1".to_string()),
            (settings.ai.model.clone(), t!("settings.ai.model_hint")),
            (String::new(), key_hint),
        ]
        .map(|(value, hint)| cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(hint)));
        ai[2].update(cx, |input, cx| input.set_masked(true, window, cx));
        for (at, input) in ai.iter().enumerate() {
            _watch.push(cx.subscribe_in(
                input,
                window,
                move |this: &mut Self, input, event: &InputEvent, window, cx| {
                    if at != 1 && matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        this.ask_models(window, cx);
                    }
                    let InputEvent::Change = event else { return };
                    let typed = input.read(cx).value().trim().to_string();
                    match at {
                        0 => this.draft.ai.endpoint = typed,
                        1 => this.draft.ai.model = typed,
                        _ => this.ai_key = Some(typed),
                    }
                    cx.notify();
                },
            ));
        }
        let names = SERVICES.iter().map(|service| service.name.to_string()).chain([t!("settings.ai.other")]);
        let chosen = service_of(&settings.ai.endpoint).unwrap_or(SERVICES.len());
        let ai_service = cx.new(|cx| {
            SelectState::new(SearchableVec::new(names.collect::<Vec<_>>()), Some(IndexPath::new(chosen)), window, cx)
        });
        _watch.push(cx.subscribe_in(
            &ai_service,
            window,
            |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                let SelectEvent::Confirm(Some(name)) = event else { return };
                let service = SERVICES.iter().find(|service| service.name == *name);
                this.draft.ai.endpoint = service.map_or("", |service| service.endpoint).to_string();
                this.draft.ai.model.clear();
                for (input, value) in [(&this.ai[0], this.draft.ai.endpoint.clone()), (&this.ai[1], String::new())] {
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
                this.ai_models.clear();
                this.ai_problem = None;
                this.ask_models(window, cx);
            },
        ));
        let ai_model = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::new()), None, window, cx).searchable(true));
        _watch.push(cx.subscribe_in(
            &ai_model,
            window,
            |this: &mut Self, _, event: &SelectEvent<SearchableVec<String>>, window, cx| {
                let SelectEvent::Confirm(Some(model)) = event else { return };
                this.ai[1].update(cx, |input, cx| input.set_value(model.clone(), window, cx));
                this.draft.ai.model = model.clone();
                cx.notify();
            },
        ));
        cx.defer_in(window, move |this, window, cx| {
            this.ask_models(window, cx);
            this.show_page(page, window, cx);
        });
        _watch.extend(account.iter().map(|pages| cx.observe(pages, |_, _, cx| cx.notify())));
        let backdrops = [true, false].map(|wide| {
            let opacity = f32::from(if wide { settings.rail_backdrop } else { settings.narrow_rail_backdrop }.opacity);
            let slider = cx.new(|_| SliderState::new().min(0.).max(100.).step(5.).default_value(opacity));
            _watch.push(cx.subscribe(&slider, move |this: &mut Self, _, event: &SliderEvent, cx| {
                let SliderEvent::Change(value) = event else { return };
                backdrop(&mut this.draft, wide).opacity = value.end().round().clamp(0., 100.) as u8;
                cx.notify();
            }));
            slider
        });
        let draft = settings.clone();
        Self {
            mail,
            owner,
            draft,
            saved: settings,
            page,
            account,
            seconds,
            days,
            folder,
            vault,
            zone,
            language,
            downloading: false,
            dictionary_problem: None,
            ldap,
            ldap_password: None,
            ai,
            ai_key: None,
            ai_service,
            ai_model,
            ai_models: Vec::new(),
            ai_problem: None,
            sent,
            backdrops,
            _watch,
        }
    }

    // Fills the model list from the server; only once AI is on, as it sends the key.
    fn ask_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let endpoint = self.draft.ai.endpoint.clone();
        if !self.draft.ai.enabled || !sm_core::ai::allowed(&endpoint) {
            return;
        }
        let (asked, typed) = (endpoint.clone(), self.ai_key.clone());
        let Ok(task) = self.mail.update(cx, |mail, _| mail.engine.ai_models(asked, typed)) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.unwrap_or_else(|error| Err(error.to_string()));
            this.update_in(cx, |this, window, cx| {
                if this.draft.ai.endpoint != endpoint {
                    return;
                }
                this.ai_problem = answer.as_ref().err().cloned();
                let models = answer.unwrap_or_default();
                let chosen = models.iter().position(|model| *model == this.draft.ai.model).map(IndexPath::new);
                this.ai_model.update(cx, |select, cx| {
                    select.set_items(SearchableVec::new(models.clone()), window, cx);
                    select.set_selected_index(chosen, window, cx);
                });
                this.ai_models = models;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(password) = self.ldap_password.take() {
            match password.is_empty() {
                true => self.vault.forget(sm_engine::DIRECTORY_SECRET),
                false => _ = self.vault.set(sm_engine::DIRECTORY_SECRET, &password),
            }
        }
        if let Some(key) = self.ai_key.take() {
            match key.is_empty() {
                true => self.vault.forget(sm_engine::AI_SECRET),
                false => _ = self.vault.set(sm_engine::AI_SECRET, &key),
            }
        }
        if self.draft == self.saved {
            return;
        }
        self.saved = self.draft.clone();
        let (mail, settings) = (self.mail.clone(), self.draft.clone());
        dialog_window::answer(self.owner, window, cx, move |window, cx| {
            let _ = mail.update(cx, |this, cx| this.change_settings(window, cx, |current| *current = settings));
        });
        cx.notify();
    }

    fn appearance_page(&self, cx: &Context<Self>) -> Vec<GroupBox> {
        let chosen = APPEARANCES.iter().position(|(appearance, _)| *appearance == self.draft.appearance);
        let themes = RadioGroup::horizontal("appearance")
            .children(APPEARANCES.map(|(_, label)| tr(label)))
            .selected_index(chosen)
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.draft.appearance = APPEARANCES[*index].0;
                cx.notify();
            }));
        let sizes = RadioGroup::horizontal("text-size")
            .children(TEXT_SCALES.map(|(_, name)| tr(name)))
            .selected_index(TEXT_SCALES.iter().position(|(scale, _)| *scale == self.draft.text_scale))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.text_scale = TEXT_SCALES[*at].0;
                cx.notify();
            }));
        let densities = RadioGroup::horizontal("density")
            .children(DENSITIES.map(|(_, name)| tr(name)))
            .selected_index(DENSITIES.iter().position(|(density, _)| *density == self.draft.density))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.density = DENSITIES[*at].0;
                cx.notify();
            }));
        let updates = Checkbox::new("check-updates")
            .label(t!("settings.updates.check"))
            .checked(self.draft.check_updates)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.draft.check_updates = *checked;
                cx.notify();
            }));
        let badge = Checkbox::new("unread-badge")
            .label(t!("settings.badge.show"))
            .checked(self.draft.unread_badge)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.draft.unread_badge = *checked;
                cx.notify();
            }));
        let tray = Checkbox::new("tray").label(t!("settings.tray.show")).checked(self.draft.tray).on_click(
            cx.listener(|this, checked: &bool, _, cx| {
                this.draft.tray = *checked;
                cx.notify();
            }),
        );
        let autostart = Checkbox::new("autostart")
            .label(t!("settings.autostart"))
            .checked(self.draft.autostart)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.draft.autostart = *checked;
                cx.notify();
            }));
        let badge =
            v_flex().gap_2().child(badge).when(cfg!(target_os = "linux"), |group| group.child(tray).child(autostart));
        let language = Select::new(&self.language).w(px(260.)).search_placeholder(t!("settings.language.find"));
        let menu_bar = Checkbox::new("menu-bar").label(t!("settings.menu_bar")).checked(self.draft.menu_bar).on_click(
            cx.listener(|this, checked: &bool, _, cx| {
                this.draft.menu_bar = *checked;
                cx.notify();
            }),
        );
        use crate::ribbon::BARS;
        let bars = RadioGroup::horizontal("command-bar")
            .children(BARS.map(|(_, label)| tr(label)))
            .selected_index(BARS.iter().position(|(bar, _)| *bar == self.draft.command_bar))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.command_bar = BARS[*at].0;
                cx.notify();
            }));
        let commands = v_flex().gap_2().child(bars).when(!cfg!(target_os = "macos"), |group| group.child(menu_bar));
        let places = RadioGroup::horizontal("tab-bar")
            .children([t!("settings.tabs.top"), t!("settings.tabs.bottom")])
            .selected_index(Some(usize::from(self.draft.tabs_bottom)))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.tabs_bottom = *at == 1;
                cx.notify();
            }));
        let window = Checkbox::new("compose-window")
            .label(t!("settings.tabs.compose_window"))
            .checked(self.draft.compose_in_window)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.draft.compose_in_window = *checked;
                cx.notify();
            }));
        let tabs = v_flex().gap_2().child(places).child(window);
        vec![
            group(t!("settings.theme"), themes),
            group(t!("settings.commands"), commands),
            group(t!("settings.tabs"), tabs),
            group(t!("settings.language"), language),
            group(t!("settings.spelling"), self.spelling(cx)),
        ]
        .into_iter()
        .chain(
            desktop_look::theme::see_through().then(|| group(t!("settings.backdrop.transparency"), self.backdrops(cx))),
        )
        .chain([
            group(t!("settings.text_size"), sizes),
            group(t!("settings.density"), densities),
            group(t!("settings.badge"), badge),
            group(t!("settings.updates"), updates),
        ])
        .collect()
    }

    // The rail over the desktop, wide and narrow: how much it covers it, and whether that is blurred.
    fn backdrops(&self, cx: &Context<Self>) -> Div {
        let blurs = desktop_look::theme::blurs();
        let row = |wide: bool, slider: &Entity<SliderState>| {
            let look = if wide { self.draft.rail_backdrop } else { self.draft.narrow_rail_backdrop };
            let shown = match look.opacity {
                100 => t!("settings.backdrop.solid"),
                0 => t!("settings.backdrop.clear"),
                opacity => t!("settings.backdrop.opacity", opacity = opacity),
            };
            let name = if wide { t!("settings.backdrop.wide") } else { t!("settings.backdrop.narrow") };
            let blur = Checkbox::new(if wide { "wide-blur" } else { "narrow-blur" })
                .label(t!("settings.backdrop.blur"))
                .checked(look.blur && blurs)
                .disabled(!blurs)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    backdrop(&mut this.draft, wide).blur = *checked;
                    cx.notify();
                }));
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .child(div().w(px(90.)).child(name))
                        .child(div().flex_1().child(Slider::new(slider)))
                        .child(div().w(px(120.)).child(shown)),
                )
                .child(div().pl(px(102.)).child(blur))
        };
        v_flex()
            .gap_2()
            .child(t!("settings.backdrop.cover"))
            .child(row(true, &self.backdrops[0]))
            .child(row(false, &self.backdrops[1]))
            .when(!blurs, |this| {
                this.child(
                    div().text_sm().text_color(cx.theme().muted_foreground).child(t!("settings.backdrop.no_blur")),
                )
            })
    }

    // The app's language's dictionary: in use, or one to download.
    fn spelling(&self, cx: &Context<Self>) -> Div {
        let language = sm_core::l10n::language();
        let name = sm_core::l10n::languages().into_iter().find(|each| each.tag == language).map(|each| each.native);
        let name = name.unwrap_or_else(|| language.to_string());
        let own = cx.global::<crate::spelling::Speller>().has_own();
        let offered = sm_core::dictionaries::for_language(language).is_some();
        let line = match (own, self.downloading) {
            (_, true) => t!("settings.spelling.downloading"),
            (None, _) => t!("settings.spelling.loading"),
            (Some(true), _) => t!("settings.spelling.found", language = name),
            (Some(false), _) if offered => t!("settings.spelling.missing", language = name),
            (Some(false), _) => t!("settings.spelling.unavailable", language = name),
        };
        let download = crate::ribbon::sized("download-dictionary")
            .small()
            .label(t!("settings.spelling.download"))
            .disabled(self.downloading)
            .on_click(cx.listener(|this, _, window, cx| this.download_dictionary(window, cx)));
        v_flex()
            .gap_2()
            .child(div().text_sm().child(line))
            .when(own == Some(false) && offered && !self.downloading, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(download)
                        .child(div().text_sm().opacity(0.7).child(t!("settings.spelling.source"))),
                )
            })
            .when_some(self.dictionary_problem.clone(), |this, problem| {
                this.child(div().text_sm().text_color(cx.theme().danger).child(problem))
            })
    }

    fn download_dictionary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let speller = cx.global::<crate::spelling::Speller>().clone();
        let (language, folder) = (sm_core::l10n::language().to_string(), speller.folder());
        let Ok(task) = self.mail.update(cx, |mail, _| mail.engine.download_dictionary(language, folder)) else {
            return;
        };
        self.downloading = true;
        self.dictionary_problem = None;
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.unwrap_or_else(|error| Err(error.to_string()));
            if answer.is_ok() {
                let loading = speller.reload();
                cx.background_executor().spawn(async move { _ = loading.join() }).await;
            }
            this.update(cx, |this, cx| {
                this.downloading = false;
                this.dictionary_problem = answer.err().map(|reason| t!("settings.spelling.failed", reason = reason));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn mail_page(&self, cx: &Context<Self>) -> Vec<GroupBox> {
        let mark_read = h_flex()
            .gap_2()
            .child(
                Checkbox::new("mark-read")
                    .label(t!("settings.mark_read.after"))
                    .checked(self.draft.mark_read)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.draft.mark_read = *on;
                        cx.notify();
                    })),
            )
            .child(NumberInput::new(&self.seconds).small().flex_none().w(px(96.)).disabled(!self.draft.mark_read))
            .child(t!("settings.mark_read.seconds"));
        let pictures = Checkbox::new("show-pictures")
            .label(t!("settings.pictures.always"))
            .checked(self.draft.show_pictures)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.draft.show_pictures = *on;
                cx.notify();
            }));
        let hint = div().text_xs().text_color(cx.theme().muted_foreground).child(t!("settings.pictures.hint"));
        let trusted =
            forgettable("pictures", &t!("settings.pictures.trusted"), &self.draft.picture_senders, cx, |settings| {
                &mut settings.picture_senders
            });
        let pictures = v_flex().gap_2().child(pictures).child(hint).children(trusted);
        let blocked =
            forgettable("blocked", &t!("settings.blocked.list"), &self.draft.blocked_senders, cx, |settings| {
                &mut settings.blocked_senders
            });
        let days = self.days.clone();
        let empty = h_flex()
            .gap_2()
            .child(
                Checkbox::new("empty-after")
                    .label(t!("settings.empty.after"))
                    .checked(self.draft.empty_after > 0)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let typed = days.read(cx).value().trim().parse::<u32>().ok().filter(|days| *days > 0);
                        this.draft.empty_after = if *on { typed.unwrap_or(30).min(365) } else { 0 };
                        cx.notify();
                    })),
            )
            .child(NumberInput::new(&self.days).small().flex_none().w(px(96.)).disabled(self.draft.empty_after == 0))
            .child(t!("settings.empty.days"));
        let empty = v_flex()
            .gap_2()
            .child(empty)
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t!("settings.empty.hint")));
        let choices = sm_core::outbox::UNDO_CHOICES;
        let undo = RadioGroup::horizontal("undo-send")
            .children(choices.map(|seconds| {
                if seconds == 0 {
                    t!("settings.undo_send.off")
                } else {
                    t!("settings.undo_send.seconds", seconds = seconds)
                }
            }))
            .selected_index(choices.iter().position(|seconds| *seconds == self.draft.undo_send))
            .on_click(cx.listener(move |this, at: &usize, _, cx| {
                this.draft.undo_send = choices[*at];
                cx.notify();
            }));
        let mut groups = vec![
            group(t!("settings.mark_read"), mark_read),
            group(t!("settings.pictures"), pictures),
            group(t!("settings.undo_send"), undo),
            group(t!("settings.empty"), empty),
        ];
        groups.extend(blocked.map(|blocked| group(t!("settings.blocked"), blocked)));
        let labels = [
            "settings.directory.address",
            "settings.directory.base",
            "settings.directory.user",
            "settings.directory.password",
        ];
        let directory = v_flex()
            .gap_1()
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(t!("settings.directory.hint")))
            .children(self.ldap.iter().zip(labels).map(|(input, label)| {
                h_flex().gap_2().child(div().w(px(110.)).text_sm().child(tr(label))).child(Input::new(input).small())
            }));
        groups.push(group(t!("settings.directory"), directory));
        let templates = self.draft.templates.iter().enumerate().map(|(at, template)| {
            h_flex().gap_2().text_xs().child(div().flex_1().child(template.label())).child(
                crate::ribbon::sized(("remove-template", at))
                    .outline()
                    .small()
                    .label(t!("settings.templates.remove"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.draft.templates.remove(at);
                        cx.notify();
                    })),
            )
        });
        if !self.draft.templates.is_empty() {
            groups.push(group(t!("settings.templates"), v_flex().gap_1().children(templates)));
        }
        groups
    }

    fn calendar_page(&self, cx: &Context<Self>) -> Vec<GroupBox> {
        let first = RadioGroup::horizontal("first-day")
            .children(FIRST_DAYS.map(|(_, name)| tr(name)))
            .selected_index(FIRST_DAYS.iter().position(|(day, _)| *day == self.draft.first_day))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.first_day = FIRST_DAYS[*at].0;
                cx.notify();
            }));
        let hours = RadioGroup::horizontal("work-hours")
            .children(WORK_HOURS.map(|(from, to)| format!("{from}–{to}")))
            .selected_index(WORK_HOURS.iter().position(|hours| *hours == self.draft.work_hours))
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.draft.work_hours = WORK_HOURS[*at];
                cx.notify();
            }));
        let scales = crate::calendar_view::TIME_SCALES;
        let scale = RadioGroup::horizontal("time-scale")
            .children(scales.map(|minutes| t!("ribbon.time_scale.minutes", minutes = minutes)))
            .selected_index(scales.iter().position(|minutes| *minutes as u32 == self.draft.time_scale))
            .on_click(cx.listener(move |this, at: &usize, _, cx| {
                this.draft.time_scale = scales[*at] as u32;
                cx.notify();
            }));
        let numbers = Checkbox::new("week-numbers")
            .label(t!("settings.week_numbers"))
            .checked(self.draft.week_numbers)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.draft.week_numbers = *on;
                cx.notify();
            }));
        let zone = Select::new(&self.zone).w(px(260.)).search_placeholder(t!("settings.zone.find"));
        vec![
            group(t!("settings.first_day"), v_flex().gap_2().child(first).child(numbers)),
            group(t!("settings.work_hours"), hours),
            group(t!("settings.time_scale"), scale),
            group(t!("settings.zone"), zone),
        ]
    }

    fn ai_page(&self, cx: &Context<Self>) -> Vec<GroupBox> {
        let muted = cx.theme().muted_foreground;
        let hint = |key: &str| div().text_xs().text_color(muted).whitespace_normal().child(tr(key));
        let on = Checkbox::new("ai-on").label(t!("settings.ai.on")).checked(self.draft.ai.enabled).on_click(
            cx.listener(|this, on: &bool, window, cx| {
                this.draft.ai.enabled = *on;
                this.ask_models(window, cx);
                cx.notify();
            }),
        );
        let row = |label: &str, field: AnyElement| {
            h_flex().gap_2().child(div().flex_none().w(px(110.)).text_sm().child(tr(label))).child(field)
        };
        let chosen = self.ai_service.read(cx).selected_index(cx).map(|at| at.row);
        let service = chosen.and_then(|at| SERVICES.get(at));
        let model = match self.ai_models.is_empty() {
            true => Input::new(&self.ai[1]).small().into_any_element(),
            false => Select::new(&self.ai_model)
                .w(px(260.))
                .placeholder(t!("settings.ai.model_choose"))
                .search_placeholder(t!("settings.ai.model_find"))
                .into_any_element(),
        };
        let endpoint = self.draft.ai.endpoint.trim();
        let refused = !endpoint.is_empty() && !sm_core::ai::allowed(endpoint);
        let server = v_flex()
            .gap_1()
            .child(on)
            .child(hint("settings.ai.hint"))
            .child(row("settings.ai.service", Select::new(&self.ai_service).w(px(260.)).into_any_element()))
            .when(service.is_none(), |group| {
                group.child(row("settings.ai.server", Input::new(&self.ai[0]).small().into_any_element())).when(
                    refused,
                    |group| {
                        group.child(div().text_xs().text_color(cx.theme().danger).child(t!("settings.ai.not_allowed")))
                    },
                )
            })
            .when(service.is_none_or(|service| service.key), |group| {
                group.child(row("settings.ai.key", Input::new(&self.ai[2]).small().into_any_element()))
            })
            .child(row("settings.ai.model", model))
            .children(self.ai_problem.as_ref().map(|problem| {
                div().text_xs().text_color(cx.theme().danger).child(crate::ai::selectable(
                    "ai-models-problem",
                    &t!("settings.ai.models_failed", reason = problem),
                ))
            }));
        let review = Checkbox::new("ai-review").label(t!("settings.ai.review")).checked(self.draft.ai.review).on_click(
            cx.listener(|this, on: &bool, _, cx| {
                this.draft.ai.review = *on;
                cx.notify();
            }),
        );
        let review = v_flex().gap_1().child(review).child(hint("settings.ai.never"));
        let count = self.sent.len();
        let log =
            crate::ribbon::sized("ai-log")
                .outline()
                .small()
                .label(t!("settings.ai.sent_open", count = count))
                .disabled(count == 0)
                .on_click(cx.listener(|this, _, window, cx| {
                    crate::ai_log::open(this.mail.clone(), this.sent.clone(), window, cx)
                }));
        let sent = v_flex().gap_1().child(hint("settings.ai.sent_hint")).child(h_flex().child(log));
        vec![
            group(t!("settings.ai.server_group"), server),
            group(t!("settings.ai.review_group"), review),
            group(t!("settings.ai.sent"), sent),
        ]
    }

    fn profile_page(&self, cx: &Context<Self>) -> Vec<GroupBox> {
        let muted = cx.theme().muted_foreground;
        let (mail, owner) = (self.mail.clone(), self.owner);
        let back_up = crate::ribbon::sized("back-up").outline().small().label(t!("settings.profile.back_up")).on_click(
            move |_, window, cx| {
                let mail = mail.clone();
                dialog_window::answer(owner, window, cx, move |window, cx| {
                    let _ = mail.update(cx, |this, cx| this.back_up(window, cx));
                });
            },
        );
        let folder = v_flex()
            .gap_2()
            .child(div().text_sm().child(self.folder.clone()))
            .child(h_flex().child(back_up))
            .child(div().text_xs().text_color(muted).child(t!("settings.profile.move_hint")));
        let this = cx.weak_entity();
        let ask = |id: &'static str, label: String, what: Ask| {
            let (this, vault) = (this.clone(), self.vault.clone());
            crate::ribbon::sized(id).outline().small().label(label).on_click(move |_, window, cx| {
                let this = this.clone();
                profile_view::ask(what, vault.clone(), window, cx, move |_, cx| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            })
        };
        let (text, buttons) = match (self.vault.has_master(), self.vault.locked()) {
            (_, true) => {
                (t!("settings.master.locked"), vec![ask("unlock", t!("settings.master.unlock"), Ask::Unlock).primary()])
            }
            (true, false) => {
                let vault = self.vault.clone();
                let forget_here = crate::ribbon::sized("forget-here")
                    .outline()
                    .small()
                    .label(t!("settings.master.forget_here"))
                    .on_click(move |_, window, cx| {
                        vault.forget_on_this_computer();
                        window.push_notification(Notification::info(t!("settings.master.forgotten")), cx);
                    });
                (
                    t!("settings.master.set"),
                    vec![
                        ask("change-master", t!("settings.master.change"), Ask::Change),
                        ask("remove-master", t!("settings.master.remove"), Ask::Remove),
                        forget_here,
                    ],
                )
            }
            (false, false) => {
                (t!("settings.master.none"), vec![ask("set-master", t!("settings.master.set_button"), Ask::Set)])
            }
        };
        let master = v_flex()
            .gap_2()
            .child(div().text_sm().whitespace_normal().child(text))
            .child(h_flex().gap_2().flex_wrap().children(buttons));
        vec![group(t!("settings.profile.folder"), folder), group(t!("settings.master"), master)]
    }

    fn show_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        let _ = self.mail.update(cx, |mail, _| mail.settings_page = page);
        if let (Some(pages), Some((page, ..))) =
            (&self.account, page.checked_sub(PAGES.len()).map(|at| ACCOUNT_PAGES[at]))
        {
            pages.update(cx, |pages, cx| pages.opened(page, window, cx));
        }
        cx.notify();
    }

    fn rail(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (selected, on_selected, hover) = (theme.primary, theme.primary_foreground, theme.foreground.opacity(0.06));
        let (muted, border) = (theme.muted_foreground, theme.border);
        let row = |index: usize, label: &'static str, icon: IconName| {
            h_flex()
                .id(("settings-page", index))
                .h(px(34.))
                .flex_none()
                .px_2()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .child(Icon::new(icon).size_4().flex_none())
                .child(div().min_w_0().truncate().child(tr(label)))
                .map(|row| match index == self.page {
                    true => row.bg(selected).text_color(on_selected),
                    false => row.hover(|style| style.bg(hover)),
                })
                .on_click(cx.listener(move |this, _, window, cx| this.show_page(index, window, cx)))
        };
        let account = self.account.as_ref().map(|pages| pages.read(cx).address.clone());
        v_flex()
            .id("settings-rail")
            .w(px(200.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .gap(px(2.))
            .p(px(6.))
            .bg(theme.muted)
            .rounded(px(8.))
            .when_some(account, |rail, address| {
                rail.child(div().px_2().py_1().text_xs().text_color(muted).truncate().child(address))
                    .children(
                        ACCOUNT_PAGES
                            .iter()
                            .enumerate()
                            .map(|(at, (_, label, icon))| row(PAGES.len() + at, label, *icon)),
                    )
                    .child(div().h(px(1.)).flex_none().my_1().bg(border))
            })
            .children(PAGES.iter().enumerate().map(|(index, (label, icon))| row(index, label, *icon)))
    }

    fn page(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let account = self.page.checked_sub(PAGES.len()).map(|at| ACCOUNT_PAGES[at]);
        let groups = match self.page {
            0 => self.appearance_page(cx),
            1 => self.mail_page(cx),
            2 => self.calendar_page(cx),
            3 => self.ai_page(cx),
            4 => self.profile_page(cx),
            _ => Vec::new(),
        };
        let of_account = account.zip(self.account.as_ref());
        let of_account = of_account.map(|((page, ..), pages)| pages.update(cx, |pages, cx| pages.page(page, cx)));
        let lined = lined(cx);
        let body = edge_scrolled(
            v_flex()
                .id("settings-page-body")
                .flex_1()
                .min_h_0()
                .gap_3()
                .pt_3()
                .when(lined, |el| el.pb_4())
                .children(groups)
                .children(of_account),
        )
        .when(lined, |el| el.mb(px(-16.)));
        let (mac, fluent) = (cx.has_global::<MacControls>(), control_style() == Some(ControlStyle::Fluent));
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .pt_1()
                    .pb_2()
                    .map(|el| match () {
                        _ if mac => el.text_base().font_semibold(),
                        _ if fluent => el.text_xl().font_semibold(),
                        _ => el.text_lg().font_semibold(),
                    })
                    .child(tr(account.map_or_else(|| PAGES[self.page].0, |(_, label, _)| label))),
            )
            .when(lined, |page| page.child(div().h(px(1.)).mr(px(-16.)).bg(cx.theme().border)))
            .child(body)
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if instant() {
            if self.draft != self.saved {
                cx.defer_in(window, |this, window, cx| this.apply(window, cx));
            }
            let close = crate::ribbon::sized("settings-close")
                .ghost()
                .small()
                .icon(IconName::Close)
                .tooltip(t!("common.close"))
                .rounded_full()
                .on_click(|_, window, cx| dialog_window::close(window, cx));
            let title = div().text_xl().font_weight(FontWeight::SEMIBOLD).child(t!("settings.title"));
            let page = h_flex()
                .w_full()
                .flex_1()
                .min_h_0()
                .items_start()
                .gap_3()
                .text_sm()
                .child(self.rail(cx))
                .child(self.page(cx));
            let heading = h_flex().justify_between().items_center().child(title).child(close);
            return v_flex().w_full().h(px(HEIGHT)).gap_4().child(heading).child(page).into_any_element();
        }
        let page = h_flex()
            .w_full()
            .map(|page| match self.owner {
                Some(_) => page.flex_1().min_h_0(),
                None => page.h(px(BODY_HEIGHT)),
            })
            .items_start()
            .gap_3()
            .text_sm()
            .child(self.rail(cx))
            .child(self.page(cx));
        let footer = self
            .owner
            .is_some()
            .then(|| line_over(div().pt_4().child(buttons(&cx.entity(), self.draft != self.saved)), px(0.), cx));
        v_flex()
            .w_full()
            .when(self.owner.is_some(), |el| el.h(px(HEIGHT)))
            .child(page)
            .children(footer)
            .into_any_element()
    }
}

fn buttons(view: &Entity<SettingsDialog>, changed: bool) -> impl IntoElement {
    let (ok, apply) = (view.clone(), view.clone());
    h_flex().gap_2().justify_end().children(ordered([
        (
            Role::Main,
            crate::ribbon::sized("settings-ok").primary().label(t!("settings.ok")).min_w(px(80.)).on_click(
                move |_, window, cx| {
                    ok.update(cx, |this, cx| this.apply(window, cx));
                    dialog_window::close(window, cx);
                },
            ),
        ),
        (
            Role::Dismiss,
            crate::ribbon::sized("settings-cancel")
                .outline()
                .label(t!("settings.cancel"))
                .min_w(px(80.))
                .on_click(|_, window, cx| dialog_window::close(window, cx)),
        ),
        (
            Role::Apply,
            crate::ribbon::sized("settings-apply")
                .outline()
                .label(t!("settings.apply"))
                .min_w(px(80.))
                .disabled(!changed)
                .on_click(move |_, window, cx| apply.update(cx, |this, cx| this.apply(window, cx))),
        ),
    ]))
}
