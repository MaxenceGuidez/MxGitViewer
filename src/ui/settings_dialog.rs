use super::help_dialog::HelpDialog;
use super::identity_dialog::IdentityDialog;
use super::layout::{SharedLayout, appearance, update_appearance};
use super::{motion, paged_dialog};
use super::theme::*;
use super::prompt::{self, Prompt};
use super::reset_dialog::ResetDialog;
use super::shortcuts::with_keys;
use super::shortcuts_page::{self, ShortcutsPage};
use super::updates::Updates;
use super::widgets::{MenuEntry as _, TextButton, button, empty_state, hinted, icon, menu_button, open_folder, weight};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Global, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::WindowExt as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::InputState;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::git::identity::Identity;
use mx_git_viewer::language::{Language, english, later, tr};
use mx_git_viewer::text;
use mx_git_viewer::logs;
use mx_git_viewer::settings::{ActionsPlace, Animations, Appearance, ConflictView, CopyNames, Interface, LogsLife, PullMode, RepositorySwitcher, Scale, Theme, TitleBarPress};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const ERASE_WARNING: &str = later("These are deleted for good:\n\n\
    • settings, and the list of open repositories\n\
    • logs\n\
    • history caches\n\
    • changelists of the repositories without a JetBrains project, and edits waiting for your IDE\n\n\
    Repositories, their files, commits and JetBrains changelists are left alone.");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Appearance,
    Themes,
    Shortcuts,
    Git,
    Application,
    Logs,
    Reset,
}

impl Page {
    const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Themes,
        Self::Shortcuts,
        Self::Git,
        Self::Application,
        Self::Logs,
        Self::Reset,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Appearance => tr("Appearance"),
            Self::Themes => tr("Themes"),
            Self::Shortcuts => tr("Shortcuts"),
            Self::Git => "Git",
            Self::Application => tr("Updates"),
            Self::Logs => tr("Logs"),
            Self::Reset => tr("Reset"),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => "app-window",
            Self::Themes => "palette",
            Self::Shortcuts => "keyboard",
            Self::Git => "git-branch",
            Self::Application => "download",
            Self::Logs => "scroll-text",
            Self::Reset => "rotate-ccw",
        }
    }

    /// What the search finds the page by, in lowercase.
    fn keywords(self) -> &'static str {
        match self {
            Self::Appearance => later("appearance design interface simple simplified complete mode layout repositories repository tabs menu dropdown git actions center right panels size shared same own conflicts merge three panes markers animations motion on off title bar click dialog close move window name copy duplicate paste file number language english french scale zoom percent bigger larger smaller text"),
            Self::Themes => later("themes colors light dark appearance minerals"),
            // it looks for them in its own lines
            Self::Shortcuts => "",
            Self::Git => later("git version update release installer download name e-mail email author identity commits signed user pull merge rebase"),
            Self::Application => later("mxgitviewer application version update release installer download new"),
            Self::Logs => later("logs log files keep days week month year errors crashes debug folder size"),
            Self::Reset => later("reset restore default clear erase delete all data cache settings"),
        }
    }

    fn matches(self, query: &str) -> bool {
        if self == Self::Shortcuts { return shortcuts_page::has(&query.to_lowercase()); }
        let is_theme = |word: &str| Theme::ALL.iter().any(|theme| theme.name().to_lowercase().contains(word));
        query.to_lowercase().split_whitespace().all(|word| {
            self.keywords().contains(word) || tr(self.keywords()).contains(word) || (self == Self::Themes && is_theme(word))
        })
    }
}

/// Set each time the user gives another name or e-mail.
struct IdentityChanged;

impl Global for IdentityChanged {}

type Erase = dyn Fn(&mut Window, &mut App);

/// Pages on the left with a search field above, content on the right.
pub struct SettingsDialog {
    search: Entity<InputState>,
    page: Page,
    git: Entity<Updates>,
    application: Entity<Updates>,
    /// Only there while its page is on screen.
    shortcuts: Option<Entity<ShortcutsPage>>,
    /// Of the appearance.
    scroll: ScrollHandle,
    themes_scroll: ScrollHandle,
    on_erase: Rc<Erase>,
    /// Bytes that the logs take, once they are counted.
    logs_weight: Option<u64>,
    /// Who the commits are made by, once it is read.
    identity: Option<Identity>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsDialog {
    pub fn open(
        [git, application]: [Entity<Updates>; 2],
        window: &mut Window,
        cx: &mut App,
        on_erase: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        git.update(cx, Updates::reopen);
        application.update(cx, Updates::reopen);
        let dialog: Entity<Self> = cx.new(|cx| {
            let search: Entity<InputState> = cx.new(|cx| hinted(later("Search settings"), window, cx));
            let subscriptions: Vec<Subscription> =
                vec![
                cx.observe(&search, |this: &mut Self, search, cx| {
                    if let Some(shortcuts) = &this.shortcuts {
                        let query: String = search.read(cx).value().to_lowercase();
                        shortcuts.update(cx, |shortcuts, cx| shortcuts.search(&query, cx));
                    }
                    cx.notify();
                }),
                cx.observe(&git, |_, _, cx| cx.notify()),
                cx.observe(&application, |_, _, cx| cx.notify()),
                cx.observe_global::<SharedLayout>(|_, cx| cx.notify()),
                cx.observe_global::<IdentityChanged>(|this: &mut Self, cx| this.read_identity(cx)),
            ];
            // a notice leads to its page
            let page: Page = match () {
                () if git.read(cx).notice().is_some() => Page::Git,
                () if application.read(cx).notice().is_some() => Page::Application,
                () => Page::Appearance,
            };
            let dialog: Self = Self {
                search,
                page,
                git,
                application,
                shortcuts: None,
                scroll: ScrollHandle::new(),
                themes_scroll: ScrollHandle::new(),
                on_erase: Rc::new(on_erase),
                logs_weight: None,
                identity: None,
                _subscriptions: subscriptions,
            };
            dialog.read_identity(cx);
            dialog
        });
        paged_dialog::open(later("Settings"), dialog, window, cx);
    }

    fn render_entry(&self, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let has_notice: bool = match page {
            Page::Appearance | Page::Themes | Page::Shortcuts | Page::Logs | Page::Reset => false,
            Page::Git => self.git.read(cx).notice().is_some(),
            Page::Application => self.application.read(cx).notice().is_some(),
        };
        paged_dialog::entry(page.name(), page.icon(), page == self.page)
            .when(has_notice, |row| row.child(notice_dot()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show(page, cx);
            }))
            .into_any_element()
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        let query: String = self.search.read(cx).value().to_lowercase();
        self.shortcuts = (page == Page::Shortcuts).then(|| cx.new(|cx| ShortcutsPage::new(&query, cx)));
        if page == Page::Logs {
            self.weigh_logs(cx);
        }
        cx.notify();
    }

    fn read_identity(&self, cx: &mut Context<Self>) {
        let identity: Task<Identity> = cx.background_executor().spawn(async { Identity::read() });
        cx.spawn(async move |this, cx| {
            let identity: Identity = identity.await;
            let _ = this.update(cx, |this, cx| {
                this.identity = Some(identity);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_git(&self, cx: &App) -> AnyElement {
        let Appearance { interface, pull, .. } = appearance(cx);
        let pulling = |label: &'static str, about: &'static str, mode: PullMode| {
            choice(label, pull == mode, move |cx| update_appearance(cx, |appearance| appearance.pull = mode))
                .child(hint(about))
                .into_any_element()
        };
        let identity: String = match &self.identity {
            None => String::new(),
            Some(identity) if identity.is_known() => format!("{} <{}>", identity.name, identity.email),
            Some(_) => tr("Nobody yet").to_owned(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(icon("user", px(15.), rgb(TEXT_DIM)))
                    .child(div().flex_none().child(tr("Author of your commits")))
                    .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_DIM)).child(identity))
                    .child(button("change-identity", tr("Change")).outline().on_click(|_, window, cx| {
                        IdentityDialog::open(tr("Save"), window, cx, |_, cx| cx.set_global(IdentityChanged));
                    })),
            )
            .when(interface != Interface::Simple || pull != PullMode::Git, |page| {
                page.child(
                    section(tr("Pull when you have commits too"), vec![
                        pulling(tr("Like Git"), tr("As your settings of Git say. They merge when they say nothing."), PullMode::Git),
                        pulling(tr("Merge"), tr("Adds a commit that joins both sides."), PullMode::Merge),
                        pulling(tr("Rebase"), tr("Puts your commits after theirs, on a single line."), PullMode::Rebase),
                    ])
                    .flex_none(),
                )
            })
            .child(div().flex_1().min_h_0().child(self.git.clone()))
            .into_any_element()
    }

    fn weigh_logs(&self, cx: &mut Context<Self>) {
        let Some(directory) = logs::directory() else { return };
        let weight: Task<u64> = cx.background_executor().spawn(async move { logs::weight(directory) });
        cx.spawn(async move |this, cx| {
            let weight: u64 = weight.await;
            let _ = this.update(cx, |this, cx| {
                this.logs_weight = Some(weight);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_logs(&self, cx: &App) -> AnyElement {
        let kept: LogsLife = appearance(cx).logs;
        let card = |label: &'static str, life: LogsLife, pick: fn(&mut App)| choice(label, kept == life, pick).into_any_element();
        let size: String = match self.logs_weight {
            Some(bytes) => text!("They take {value} on this computer.", value = weight(bytes)),
            None => String::new(),
        };
        let folder: Option<PathBuf> = logs::directory().map(Path::to_owned);
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(14.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Keep the logs for")))
            .child(div().flex().w_full().gap(px(14.)).children([
                card(tr("1 week"), LogsLife::Week, |cx| update_appearance(cx, |appearance| appearance.logs = LogsLife::Week)),
                card(tr("1 month"), LogsLife::Month, |cx| update_appearance(cx, |appearance| appearance.logs = LogsLife::Month)),
                card(tr("3 months"), LogsLife::Quarter, |cx| update_appearance(cx, |appearance| appearance.logs = LogsLife::Quarter)),
                card(tr("1 year"), LogsLife::Year, |cx| update_appearance(cx, |appearance| appearance.logs = LogsLife::Year)),
            ]))
            .child(div().text_color(rgb(TEXT_DIM)).child(
                tr("What you do, commands of Git, warnings, errors and crashes are written in one file per day, to find out what \
                 went wrong. They are never sent anywhere, and passwords are hidden."),
            ))
            .child(div().text_color(rgb(TEXT_DIM)).child(size))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("show-logs", tr("Show logs")).outline().on_click(|_, window, cx| {
                        window.close_dialog(cx);
                        window.defer(cx, HelpDialog::open_logs);
                    }))
                    .children(folder.map(|folder| {
                        button("logs-folder", tr("Open folder")).outline().on_click(move |_, _, _| open_folder(&folder))
                    })),
            )
            .into_any_element()
    }

    fn render_reset(&self) -> AnyElement {
        let on_erase: Rc<Erase> = self.on_erase.clone();
        let section = |title: &'static str, text: &'static str, button: TextButton| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(10.))
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
                .child(div().text_color(rgb(TEXT_DIM)).child(text))
                .child(button)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(26.))
            .child(section(
                tr("Default settings"),
                tr("Choose, among what you changed, what goes back to what it was at first. Your language, your interface and your repositories stay."),
                button("reset", tr("Reset to defaults")).outline().on_click(|_, window, cx| ResetDialog::open(window, cx)),
            ))
            .child(section(
                tr("All data"),
                tr("Starts over as if MxGitViewer had never been opened. Your repositories, their files and their commits are left alone."),
                button("erase", tr("Clear everything")).danger().on_click(move |_, window, cx| {
                    let on_erase: Rc<Erase> = on_erase.clone();
                    let prompt: Prompt = Prompt::new(tr("Clear everything?"), tr("Clear everything"))
                        .message(tr(ERASE_WARNING))
                        .danger();
                    prompt::open(prompt, window, cx, move |_, window, cx| {
                        let on_erase: Rc<Erase> = on_erase.clone();
                        window.defer(cx, move |window, cx| {
                            window.close_all_dialogs(cx);
                            on_erase(window, cx);
                        });
                    });
                }),
            ))
            .into_any_element()
    }
}

fn section(title: impl Into<SharedString>, choices: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title.into()))
        .child(div().flex().gap(px(14.)).children(choices))
}

fn render_appearance(scroll: &ScrollHandle, cx: &App) -> AnyElement {
    let (switcher, place): (RepositorySwitcher, ActionsPlace) =
        (appearance(cx).repository_switcher, appearance(cx).actions_place);
    let Appearance { has_own_layouts, interface, conflicts, animations, title_bar, copy_names, scale, .. } = appearance(cx);
    // people who are not developers can do without the markers, unless they are already there
    let has_conflicts: bool = interface != Interface::Simple || conflicts == ConflictView::Markers;
    let block = |width: f32, color: Color| div().flex_none().h(px(8.)).w(px(width)).rounded(px(3.)).bg(rgb(color));
    let bar = || div().flex().items_center().size_full().px(px(10.)).gap(px(5.));
    let actions = || div().flex().gap(px(5.)).children([ACCENT; 3].map(|color| block(22., color)));
    let content = div()
        .id("appearance")
        .flex()
        .flex_col()
        .size_full()
        .pr(px(14.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .gap(px(22.))
        .child(section(tr("Language"), vec![language_menu().into_any_element()]))
        .child(section(tr("Size of the interface"), vec![scale_menu(scale).into_any_element()]))
        .child(section(with_keys("Interface (Ctrl+Shift+M)", cx).into_owned(), vec![
            choice(tr("Simple"), interface == Interface::Simple, |cx| {
                update_appearance(cx, |appearance| appearance.interface = Interface::Simple);
            })
            .child(hint(promise(Interface::Simple)))
            .into_any_element(),
            choice(tr("Complete"), interface == Interface::Complete, |cx| {
                update_appearance(cx, |appearance| appearance.interface = Interface::Complete);
            })
            .child(hint(promise(Interface::Complete)))
            .into_any_element(),
            choice(tr("Expert"), interface == Interface::Expert, |cx| {
                update_appearance(cx, |appearance| appearance.interface = Interface::Expert);
            })
            .child(hint(promise(Interface::Expert)).text_color(rgb(EXPERT)))
            .into_any_element(),
        ]))
        .when(has_conflicts, |page| {
            page.child(section(tr("Files in conflict"), vec![
                choice(tr("Three panes"), conflicts == ConflictView::Panes, |cx| {
                    update_appearance(cx, |appearance| appearance.conflicts = ConflictView::Panes);
                })
                .child(merge_miniature())
                .child(hint(tr("Yours, the result and theirs side by side")))
                .into_any_element(),
                choice(tr("Git markers"), conflicts == ConflictView::Markers, |cx| {
                    update_appearance(cx, |appearance| appearance.conflicts = ConflictView::Markers);
                })
                .child(markers_miniature())
                .child(hint(tr("The file as Git writes it, to edit by hand")))
                .into_any_element(),
            ]))
        })
        .child(section(tr("Repositories"), vec![
            choice(tr("Tabs"), switcher == RepositorySwitcher::Tabs, |cx| {
                update_appearance(cx, |appearance| appearance.repository_switcher = RepositorySwitcher::Tabs);
            })
            .child(preview(bar().child(block(44., ACCENT)).children([block(44., TEXT_FAINT), block(44., TEXT_FAINT)])))
            .into_any_element(),
            choice(tr("Dropdown"), switcher == RepositorySwitcher::Menu, |cx| {
                update_appearance(cx, |appearance| appearance.repository_switcher = RepositorySwitcher::Menu);
            })
            .child(preview(bar().child(block(60., ACCENT)).child(icon("chevron-down", px(12.), rgb(TEXT_DIM)))))
            .into_any_element(),
        ]))
        .child(section(tr("Git actions"), vec![
            choice(tr("Center"), place == ActionsPlace::Center, |cx| {
                update_appearance(cx, |appearance| appearance.actions_place = ActionsPlace::Center);
            })
            .child(preview(bar().justify_center().child(actions())))
            .into_any_element(),
            choice(tr("Right"), place == ActionsPlace::Right, |cx| {
                update_appearance(cx, |appearance| appearance.actions_place = ActionsPlace::Right);
            })
            .child(preview(bar().justify_end().child(actions())))
            .into_any_element(),
        ]))
        .child(section(tr("Open panels and their sizes"), vec![
            choice(tr("Same for every repository"), !has_own_layouts, |cx| {
                update_appearance(cx, |appearance| appearance.has_own_layouts = false);
            })
            .child(div().flex().gap(px(8.)).children([miniature(0.35, 0.), miniature(0.35, 0.)]))
            .into_any_element(),
            choice(tr("Own to each repository"), has_own_layouts, |cx| {
                update_appearance(cx, |appearance| appearance.has_own_layouts = true);
            })
            .child(div().flex().gap(px(8.)).children([miniature(0.35, 0.), miniature(0.2, 0.45)]))
            .into_any_element(),
        ]))
        .child(section(tr("Names of copies"), vec![copy_names_menu(copy_names).into_any_element()]))
        .child(section(tr("Animations"), vec![
            choice(tr("On"), animations == Animations::On, |cx| {
                update_appearance(cx, |appearance| appearance.animations = Animations::On);
            })
            // the choice would seem broken otherwise
            .when(motion::is_reduced(), |card| card.child(hint(tr("Windows turns them off, in its accessibility settings"))))
            .into_any_element(),
            choice(tr("Off"), animations == Animations::Off, |cx| {
                update_appearance(cx, |appearance| appearance.animations = Animations::Off);
            })
            .into_any_element(),
        ]))
        .child(section(tr("Click on the title bar while a dialog is open"), vec![
            choice(tr("Close the dialog"), title_bar == TitleBarPress::ClosesDialog, |cx| {
                update_appearance(cx, |appearance| appearance.title_bar = TitleBarPress::ClosesDialog);
            })
            .into_any_element(),
            choice(tr("Move the window"), title_bar == TitleBarPress::MovesWindow, |cx| {
                update_appearance(cx, |appearance| appearance.title_bar = TitleBarPress::MovesWindow);
            })
            .into_any_element(),
        ]));
    div().relative().size_full().child(content).child(Scrollbar::vertical(scroll)).into_any_element()
}

/// Every theme as a small window, the dark ones first.
fn render_themes(scroll: &ScrollHandle, cx: &App) -> AnyElement {
    let chosen: Theme = appearance(cx).theme;
    let group = |title: &'static str, has_dark: bool| {
        let themes = Theme::ALL.into_iter().filter(move |&theme| is_dark(theme) == has_dark);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(10.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().grid().grid_cols(4).gap(px(10.)).children(themes.map(|theme| theme_card(theme, theme == chosen))))
    };
    let content = div()
        .id("themes")
        .flex()
        .flex_col()
        .size_full()
        .pr(px(14.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .gap(px(22.))
        .child(group(tr("Dark"), true))
        .child(group(tr("Light"), false));
    div().relative().size_full().child(content).child(Scrollbar::vertical(scroll)).into_any_element()
}

/// Window in miniature with the colors of a theme, and its name.
fn theme_card(theme: Theme, is_on: bool) -> Stateful<Div> {
    let color = |color: Color| sample(theme, color);
    let line = |width: f32, tone: Color| div().h(px(4.)).w(relative(width)).rounded(px(2.)).bg(color(tone));
    let island = || div().flex().flex_col().justify_center().gap(px(6.)).px(px(7.)).rounded_t(px(5.)).bg(color(ISLAND));
    div()
        .id(theme.name())
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(8.))
        .overflow_hidden()
        .border_2()
        .border_color(rgb(if is_on { LINK } else { CONTROL_BORDER }))
        .when(!is_on, |card| card.hover(|style| style.border_color(rgb(TEXT_FAINT))))
        .bg(color(WINDOW))
        .child(
            div()
                .flex()
                .h(px(62.))
                .pt(px(7.))
                .px(px(7.))
                .gap(px(4.))
                .child(island().w(relative(0.34)).children([line(0.9, ACCENT), line(0.7, TEXT_DIM)]))
                .child(island().flex_1().children([line(0.85, TEXT), line(0.5, CODE_KEYWORD), line(0.7, CODE_STRING)])),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .h(px(30.))
                .text_color(color(TEXT))
                .child(theme.name())
                .when(is_on, |row| row.child(icon("check", px(14.), color(LINK)))),
        )
        .on_click(move |_, _, cx| {
            logs::action(format_args!("Choice “{}”", theme.name()));
            update_appearance(cx, |appearance| appearance.theme = theme);
        })
}

/// Window in miniature, with a panel on the left and one at the bottom.
fn miniature(left: f32, bottom: f32) -> Div {
    let block = || div().rounded(px(2.)).bg(rgb(TEXT_FAINT));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .h(px(46.))
        .p(px(5.))
        .gap(px(3.))
        .rounded(px(5.))
        .bg(rgb(WINDOW))
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap(px(3.))
                .child(block().h_full().w(relative(left)).bg(rgb(ACCENT)))
                .child(block().h_full().flex_1()),
        )
        .when(bottom > 0., |window| window.child(block().w_full().h(relative(bottom)).bg(rgb(ACCENT))))
}

fn merge_miniature() -> Div {
    let line = |width: f32, color: Color| div().h(px(4.)).w(relative(width)).rounded(px(2.)).bg(rgb(color));
    let pane = |color: Color| {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .justify_center()
            .gap(px(5.))
            .px(px(6.))
            .rounded(px(3.))
            .bg(rgb(ISLAND))
            .children([line(0.7, TEXT_FAINT), line(0.9, color), line(0.5, TEXT_FAINT)])
    };
    div().flex().h(px(58.)).p(px(5.)).gap(px(3.)).rounded(px(5.)).bg(rgb(WINDOW)).children([ACCENT, GREEN, PURPLE].map(pane))
}

fn markers_miniature() -> Div {
    let line = |text: &'static str, color: Color| div().line_height(px(11.)).text_color(rgb(color)).child(text);
    div()
        .flex()
        .flex_col()
        .justify_center()
        .h(px(58.))
        .px(px(10.))
        .rounded(px(5.))
        .bg(rgb(WINDOW))
        .font_family(MONO_FONT)
        .text_size(px(9.))
        .children([
            line("<<<<<<< HEAD", TEXT_DIM),
            line("yours", LINK),
            line("=======", TEXT_DIM),
            line("theirs", PURPLE),
        ])
}

/// What each interface is for, in the settings and in the welcome.
pub fn promise(interface: Interface) -> &'static str {
    tr(match interface {
        Interface::Simple => later("The basic tools of Git, to save and share your work simply."),
        Interface::Complete => later("Every tool of Git, to master your branches, your changelists and your history."),
        Interface::Expert => later("The complete interface, and the right to rewrite commits that are already on the server."),
    })
}

pub fn hint(text: &'static str) -> Div {
    div().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(text)
}

/// Title bar in miniature.
fn preview(bar: Div) -> Div {
    div().h(px(30.)).w_full().rounded(px(5.)).bg(rgb(WINDOW)).child(bar)
}

/// Every language, each one under its own name.
pub fn language_menu() -> impl IntoElement {
    let current: Language = Language::current();
    let label: Div = div()
        .flex()
        .items_center()
        .justify_between()
        .w(px(160.))
        .text_size(FONT_SIZE)
        .child(current.name())
        .child(icon("chevron-down", px(12.), rgb(TEXT_DIM)));
    menu_button("language", label).border_1().border_color(rgb(CONTROL_BORDER)).px(px(10.)).dropdown_menu(move |menu, _, _| {
        [Language::English, Language::French].into_iter().fold(menu.min_w(px(180.)), |menu, language| {
            let entry: PopupMenuItem = PopupMenuItem::new(language.name()).checked(language == current);
            menu.item(entry.on_choose(move |_, _, cx| {
                update_appearance(cx, |appearance| appearance.language = language);
            }))
        })
    })
}

/// Every size, in percent of the one that Windows asks for.
fn scale_menu(current: Scale) -> impl IntoElement {
    let name = |scale: Scale| format!("{} %", scale.percent());
    let label: Div = div()
        .flex()
        .items_center()
        .justify_between()
        .w(px(160.))
        .text_size(FONT_SIZE)
        .child(name(current))
        .child(icon("chevron-down", px(12.), rgb(TEXT_DIM)));
    menu_button("scale", label).border_1().border_color(rgb(CONTROL_BORDER)).px(px(10.)).dropdown_menu(move |menu, _, _| {
        Scale::ALL.into_iter().fold(menu.min_w(px(180.)), |menu, scale| {
            let entry: PopupMenuItem = PopupMenuItem::new(name(scale)).checked(scale == current);
            menu.item(entry.on_choose(move |_, _, cx| update_appearance(cx, |appearance| appearance.scale = scale)))
        })
    })
}

/// Every way to name copies, each one with the names that it gives.
fn copy_names_menu(current: CopyNames) -> impl IntoElement {
    let example = |names: CopyNames| [1, 2].map(|rank| format!("photo{}.png", names.suffix(rank))).join(", ");
    let label: Div = div()
        .flex()
        .items_center()
        .justify_between()
        .w(px(300.))
        .text_size(FONT_SIZE)
        .child(example(current))
        .child(icon("chevron-down", px(12.), rgb(TEXT_DIM)));
    menu_button("copy-names", label).border_1().border_color(rgb(CONTROL_BORDER)).px(px(10.)).dropdown_menu(move |menu, _, _| {
        CopyNames::ALL.into_iter().fold(menu.min_w(px(320.)), |menu, names| {
            let entry: PopupMenuItem = PopupMenuItem::new(example(names)).checked(names == current);
            menu.item(entry.on_choose(move |_, _, cx| update_appearance(cx, |appearance| appearance.copy_names = names)))
        })
    })
}

/// Option of a setting, shown as a card with its preview.
pub fn choice(label: &'static str, is_on: bool, pick: impl Fn(&mut App) + 'static) -> Stateful<Div> {
    div()
        .id(label)
        .flex()
        .flex_col()
        // same width for all, less when there are three
        .flex_1()
        .min_w_0()
        .max_w(px(250.))
        .p(px(10.))
        .gap(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(if is_on { ACCENT } else { CONTROL_BORDER }))
        .when(!is_on, |card| card.hover(|style| style.bg(rgb(CONTROL_HOVER))))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(16.))
                .child(label)
                .when(is_on, |row| row.child(icon("check", px(14.), rgb(LINK)))),
        )
        .on_click(move |_, _, cx| {
            logs::action(format_args!("Choice “{}”", english(label)));
            pick(cx);
        })
}

/// Mark of something new to see.
pub fn notice_dot() -> gpui::Div {
    div().flex_none().size(px(8.)).rounded_full().bg(rgb(ACCENT))
}

impl Render for SettingsDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query: String = self.search.read(cx).value().to_string();
        let found: Vec<Page> = Page::ALL.into_iter().filter(|page| page.matches(&query)).collect();
        // the search leads to the first page it finds
        if let (false, Some(first)) = (found.contains(&self.page), found.first()) {
            self.show(*first, cx);
        }
        let content: AnyElement = match self.page {
            _ if found.is_empty() => empty_state(tr("Nothing found")).into_any_element(),
            Page::Appearance => render_appearance(&self.scroll, cx),
            Page::Themes => render_themes(&self.themes_scroll, cx),
            Page::Shortcuts => self.shortcuts.clone().map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
            Page::Git => self.render_git(cx),
            Page::Application => self.application.clone().into_any_element(),
            Page::Logs => self.render_logs(cx),
            Page::Reset => self.render_reset(),
        };
        let entries: Vec<AnyElement> = found.iter().map(|&page| self.render_entry(page, cx)).collect();
        paged_dialog::render(&self.search, entries, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_found_by_what_they_contain() {
        assert!(Page::Git.matches(""));
        assert!(Page::Git.matches("Git upd"));
        assert!(!Page::Git.matches("git theme"));
        assert!(Page::Appearance.matches("repositories drop"));
        assert!(Page::Appearance.matches("conflict marker"));
        assert!(Page::Appearance.matches("animation"));
        assert!(Page::Appearance.matches("name copy"));
        assert!(Page::Themes.matches("jade"));
        assert!(Page::Themes.matches("dark theme"));
        assert!(!Page::Appearance.matches("jade"));
        assert!(Page::Logs.matches("keep log"));
        assert!(Page::Shortcuts.matches("Shortcuts"));
        assert!(Page::Shortcuts.matches("ctrl+shift+f"));
    }
}
