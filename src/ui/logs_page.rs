//! Page of the help with everything that happened, one day at a time.

use super::theme::*;
use super::time;
use super::widgets::{
    MenuEntry as _, button, copy, empty_state, icon, icon_button, menu_button, open_in_explorer, selectable, small_button,
    weight,
};
use crate::memory;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, ScrollHandle, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder as _, px, rgb, rgba, uniform_list,
};
use gpui_base::TextSelection;
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::scroll::Scrollbar;
use jiff::civil::Date;
use mx_git_viewer::language::tr;
use mx_git_viewer::logs::{self, Day, Kind, Line};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const LINE: Pixels = px(20.);
/// Characters of a line that can fit on screen, and then some.
const MAX_SHOWN: usize = 300;
/// Time between two looks at what was written since.
const PERIOD: Duration = Duration::from_millis(500);

/// Entries to keep on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    All,
    Actions,
    Git,
    Warnings,
    Errors,
}

impl Level {
    const ALL: [Self; 5] = [Self::All, Self::Actions, Self::Git, Self::Warnings, Self::Errors];

    fn name(self) -> &'static str {
        match self {
            Self::All => tr("All"),
            Self::Actions => tr("Actions"),
            Self::Git => tr("Git"),
            Self::Warnings => tr("Warnings"),
            Self::Errors => tr("Errors"),
        }
    }

    fn kinds(self) -> &'static [Kind] {
        match self {
            Self::All => &Kind::ALL,
            Self::Actions => &[Kind::Action],
            Self::Git => &[Kind::Git],
            Self::Warnings => &[Kind::Warning],
            Self::Errors => &[Kind::Error, Kind::Crash],
        }
    }

    fn color(self) -> u32 {
        self.kinds().first().filter(|_| self != Self::All).map_or(TEXT_DIM, |kind| color_of(*kind))
    }
}

fn color_of(kind: Kind) -> u32 {
    match kind {
        Kind::Start => GREEN,
        Kind::Info => TEXT_DIM,
        Kind::Action => LINK,
        Kind::Git => PURPLE,
        Kind::Warning => YELLOW,
        Kind::Error | Kind::Crash => RED,
    }
}

pub struct LogsPage {
    directory: PathBuf,
    /// Days that have a file, the last one first.
    days: Vec<Date>,
    /// The one on screen.
    day: Option<Arc<Day>>,
    level: Level,
    /// In lowercase.
    query: String,
    /// Lines of the day that are shown.
    rows: Vec<u32>,
    /// First line of the entry that is shown whole.
    selected: Option<usize>,
    /// Line under the last right click.
    pointed: Option<usize>,
    /// Puts the last line on screen once the rows are there.
    goes_to_end: bool,
    scroll: UniformListScrollHandle,
    entry_scroll: ScrollHandle,
    read_task: Option<Task<()>>,
    filter_task: Option<Task<()>>,
    _follow_task: Task<()>,
    _subscription: Subscription,
}

impl LogsPage {
    /// None when the application has no folder to write in.
    pub fn read_new(query: &str, cx: &mut App) -> Option<Entity<Self>> {
        let directory: PathBuf = logs::directory()?.to_owned();
        Some(cx.new(|cx| Self::new(directory, query, cx)))
    }

    fn new(directory: PathBuf, query: &str, cx: &mut Context<Self>) -> Self {
        let follow_task: Task<()> = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PERIOD).await;
                let Ok(look) = this.update(cx, Self::look) else { return };
                look.await;
            }
        });
        let mut page: Self = Self {
            directory,
            days: Vec::new(),
            day: None,
            level: Level::All,
            query: query.to_owned(),
            rows: Vec::new(),
            selected: None,
            pointed: None,
            goes_to_end: true,
            scroll: UniformListScrollHandle::new(),
            entry_scroll: ScrollHandle::new(),
            read_task: None,
            filter_task: None,
            _follow_task: follow_task,
            _subscription: cx.on_release(|this, cx| {
                this.day = None;
                cx.background_executor().spawn(async { memory::give_back() }).detach();
            }),
        };
        page.read(None, cx);
        page
    }

    /// Reads a day, the last one by default.
    fn read(&mut self, date: Option<Date>, cx: &mut Context<Self>) {
        let directory: PathBuf = self.directory.clone();
        let read: Task<(Vec<Date>, Option<Day>)> = cx.background_executor().spawn(async move {
            logs::flush();
            let days: Vec<Date> = logs::days(&directory);
            // its file can be gone
            let date: Option<Date> = date.filter(|date| days.contains(date)).or_else(|| days.first().copied());
            let day: Option<Day> = date.map(|date| memory::on_own_thread(|| Day::read(&directory, date)));
            memory::give_back();
            (days, day)
        });
        self.read_task = Some(cx.spawn(async move |this, cx| {
            let (days, day) = read.await;
            let _ = this.update(cx, |this, cx| {
                this.days = days;
                this.day = day.map(Arc::new);
                this.selected = None;
                this.pointed = None;
                this.goes_to_end = true;
                this.read_task = None;
                this.filter(cx);
            });
        }));
    }

    /// Follows what is written while the page is open.
    fn look(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if self.read_task.is_some() { return Task::ready(()); }
        let Some(day) = &self.day else {
            // everything was deleted, until something is written again
            self.read(None, cx);
            return Task::ready(());
        };
        let (directory, date, end): (PathBuf, Date, u64) = (self.directory.clone(), day.date, day.end());
        let look = cx.background_executor().spawn(async move {
            (logs::days(&directory), Day::read_more(&directory, date, end))
        });
        cx.spawn(async move |this, cx| {
            let (days, more) = look.await;
            let _ = this.update(cx, |this, cx| {
                // another day was chosen meanwhile
                if this.read_task.is_some() || this.day.as_ref().is_none_or(|day| day.date != date) { return; }
                let was_last: bool = this.days.first() == Some(&date);
                let has_new_day: bool = days.first().is_some_and(|last| *last > date);
                if this.days != days {
                    this.days = days;
                    cx.notify();
                }
                // midnight: goes on with the next day, for who was looking at the end
                if was_last && has_new_day && this.is_at_end() { return this.read(None, cx); }
                match more {
                    None => this.read(Some(date), cx),
                    Some((content, end)) if !content.is_empty() => this.extend(&content, end, cx),
                    Some(_) => {}
                }
            });
        })
    }

    fn extend(&mut self, content: &str, end: u64, cx: &mut Context<Self>) {
        let is_at_end: bool = self.is_at_end();
        let Some(day) = &mut self.day else { return };
        let count: usize = day.lines.len();
        Arc::make_mut(day).extend(content, end);
        // the last filter does not know about them yet
        if self.filter_task.is_some() {
            self.goes_to_end |= is_at_end;
            return self.filter(cx);
        }
        self.rows.extend(day.matching(count, self.level.kinds(), &self.query));
        if is_at_end {
            self.go_to_end();
        }
        cx.notify();
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let Some(day) = self.day.clone() else {
            self.rows.clear();
            return cx.notify();
        };
        let (level, query): (Level, String) = (self.level, self.query.clone());
        let filter: Task<Vec<u32>> =
            cx.background_executor().spawn(async move { day.matching(0, level.kinds(), &query) });
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            let rows: Vec<u32> = filter.await;
            let _ = this.update(cx, |this, cx| {
                this.rows = rows;
                this.filter_task = None;
                if std::mem::take(&mut this.goes_to_end) {
                    this.go_to_end();
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Shows the entries that have every word, in lowercase.
    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.query == query { return; }
        self.query = query.to_owned();
        self.goes_to_end = true;
        self.filter(cx);
    }

    /// Copies what the filter and the search show.
    fn copy_all(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(day) = &self.day else { return };
        let text: String = day.copy(self.rows.iter().map(|line| *line as usize));
        copy(text, tr("Logs"), window, cx);
    }

    /// Menu of the lines.
    fn menu(&self, menu: PopupMenu, cx: &mut Context<Self>) -> PopupMenu {
        let page: Entity<Self> = cx.entity();
        let entry: Option<String> = self.day.as_ref().zip(self.pointed).map(|(day, line)| day.copy(day.entry(line)));
        menu.when_some(entry, |menu, entry| {
            menu.item(PopupMenuItem::new(tr("Copy")).on_choose(move |_, window, cx| copy(entry.clone(), tr("Entry"), window, cx)))
        })
        .item(
            PopupMenuItem::new(tr("Copy all"))
                .on_choose(move |_, window, cx| page.update(cx, |page, cx| page.copy_all(window, cx))),
        )
    }

    fn is_at_end(&self) -> bool {
        let handle: ScrollHandle = self.scroll.0.borrow().base_handle.clone();
        -handle.offset().y >= handle.max_offset().y - LINE
    }

    fn go_to_end(&self) {
        self.scroll.scroll_to_item(self.rows.len().saturating_sub(1), ScrollStrategy::Bottom);
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let today: Date = time::today();
        let date: Option<Date> = self.day.as_ref().map(|day| day.date);
        let label: String = date.map_or_else(|| tr("Today").into(), |date| time::day(date, today));
        let (days, page) = (self.days.clone(), cx.entity());
        let choice = menu_button(
            "log-day",
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(FONT_SIZE)
                .child(label)
                .child(icon("chevron-down", px(12.), rgb(TEXT_DIM))),
        )
        .dropdown_menu(move |menu, _, _| {
            days.iter().fold(menu.scrollable(true).max_h(px(380.)), |menu, &day| {
                let page = page.clone();
                let entry: PopupMenuItem = PopupMenuItem::new(time::day(day, today)).checked(date == Some(day));
                menu.item(entry.on_choose(move |_, _, cx| page.update(cx, |page, cx| page.read(Some(day), cx))))
            })
        });
        let size: Option<String> = self.day.as_ref().map(|day| weight(day.end()));
        let size: Div = div().flex_none().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).children(size);
        let levels = Level::ALL.map(|level| self.render_level(level, cx));
        div().flex().flex_none().items_center().gap(px(4.)).child(choice).child(size).child(div().flex_1()).children(levels)
    }

    fn render_level(&self, level: Level, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_on: bool = self.level == level;
        let count: usize =
            self.day.as_ref().map_or(0, |day| level.kinds().iter().map(|kind| day.count(*kind)).sum());
        div()
            .id(level.name())
            .flex()
            .items_center()
            .h(CONTROL_HEIGHT)
            .px(px(9.))
            .gap(px(6.))
            .rounded(CONTROL_RADIUS)
            .when(is_on, |chip| chip.bg(rgb(SELECTION)))
            .when(!is_on, |chip| chip.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(div().size(px(7.)).rounded_full().bg(rgb(level.color())))
            .child(level.name())
            .child(div().text_size(SMALL_FONT_SIZE).text_color(rgb(TEXT_DIM)).child(count.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("Logs “{}”", level.name()));
                // the same one again shows everything
                this.level = if this.level == level { Level::All } else { level };
                this.goes_to_end = true;
                this.filter(cx);
            }))
    }

    fn render_line(&self, day: &Day, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let index: usize = self.rows[row] as usize;
        let Line { kind, is_first, process, .. } = day.lines[index];
        let color: u32 = color_of(kind);
        let text: &str = day.text(index);
        let text: String = text[..text.floor_char_boundary(MAX_SHOWN)].to_owned();
        let entry: Range<usize> = self.selected.map_or(0..0, |selected| day.entry(selected));
        let is_selected: bool = entry.contains(&index);
        let is_pointed: bool = !is_selected && self.pointed.is_some_and(|pointed| day.entry(pointed).contains(&index));
        let tint: Option<u32> = match kind {
            Kind::Start => Some(0x73bd7914),
            Kind::Warning => Some(0xf5d2730f),
            Kind::Error => Some(0xe0716c1c),
            Kind::Crash => Some(0xe0716c3d),
            _ => None,
        };
        let text_color: u32 = match kind {
            Kind::Info | Kind::Action | Kind::Git if is_first => TEXT,
            Kind::Info | Kind::Action | Kind::Git => TEXT_DIM,
            _ => color,
        };
        let word: Div = div().flex_none().w(px(54.));
        let word: Div = match kind {
            _ if !is_first => word,
            // the one not to miss
            Kind::Crash => word.child(
                div().w(px(46.)).px(px(4.)).rounded(px(3.)).line_height(px(16.)).bg(rgb(RED)).text_color(rgb(ISLAND)).child(kind.word()),
            ),
            kind => word.text_color(rgb(color)).child(kind.word()),
        };
        div()
            .id(row)
            .flex()
            .items_center()
            .h(LINE)
            .w_full()
            .px(px(8.))
            .gap(px(8.))
            .font_family(MONO_FONT)
            .text_size(px(11.5))
            .when_some(tint.filter(|_| !is_selected), |line, tint| line.bg(rgba(tint)))
            .when(is_pointed, |line| line.bg(rgb(CONTROL_HOVER)))
            .when(is_selected, |line| line.bg(rgb(SELECTION)))
            .when(!is_selected, |line| line.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(div().flex_none().w(px(84.)).text_color(rgb(TEXT_FAINT)).child(day.time(index).to_owned()))
            .when(day.is_shared, |line| {
                let process: String = if is_first { process.to_string() } else { String::new() };
                line.child(div().flex_none().w(px(44.)).text_color(rgb(TEXT_FAINT)).child(process))
            })
            .child(word)
            .child(div().flex_1().min_w_0().truncate().text_color(rgb(text_color)).child(text))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = if is_selected { None } else { Some(index) };
                this.entry_scroll.set_offset(gpui::Point::default());
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| {
                this.pointed = Some(index);
                cx.notify();
            }))
            .into_any_element()
    }

    /// The whole text of an entry, on as many lines as it takes.
    fn render_entry(&self, day: &Day, selected: usize, cx: &mut Context<Self>) -> AnyElement {
        let entry: Range<usize> = day.entry(selected);
        let Line { kind, process, .. } = day.lines[entry.start];
        let title: String = format!("{} · {} · process {process}", day.time(entry.start), kind.word());
        let text: String = entry.clone().map(|line| day.text(line)).collect::<Vec<&str>>().join("\n");
        let copied: String = day.copy(entry.clone());
        let whole: String = copied.clone();
        div()
            .id("log-details")
            .flex()
            .flex_col()
            .flex_none()
            .rounded(CONTROL_RADIUS)
            .bg(rgb(ISLAND))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(28.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .gap(px(4.))
                    .text_size(SMALL_FONT_SIZE)
                    .text_color(rgb(color_of(kind)))
                    .child(div().flex_1().child(title))
                    .child(
                        small_button("copy-entry", "copy", tr("Copy"))
                            .on_click(move |_, window, cx| copy(copied.clone(), tr("Entry"), window, cx)),
                    )
                    .child(small_button("close-entry", "x", tr("Close")).on_click(cx.listener(|this, _, _, cx| {
                        this.selected = None;
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .id("log-entry")
                    .max_h(px(150.))
                    .overflow_y_scroll()
                    .track_scroll(&self.entry_scroll)
                    .px(px(10.))
                    .pb(px(8.))
                    .font_family(MONO_FONT)
                    .text_size(px(11.5))
                    .child(selectable(("log-text", entry.start), text)),
            )
            .context_menu(move |menu, window, cx| {
                let selected: String = TextSelection::selected_text(window, cx).trim().to_owned();
                let (text, what): (String, &'static str) =
                    if selected.is_empty() { (whole.clone(), tr("Entry")) } else { (selected, tr("Text")) };
                menu.item(PopupMenuItem::new(tr("Copy")).on_choose(move |_, window, cx| copy(text.clone(), what, window, cx)))
            })
            .into_any_element()
    }

    fn render_list(&self, day: Arc<Day>, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            // the search is quicker than the eye
            let text: &str = if self.filter_task.is_some() { "" } else { tr("Nothing found") };
            return empty_state(SharedString::new_static(text)).into_any_element();
        }
        let list = uniform_list("log-lines", self.rows.len(), cx.processor(move |this, range: Range<usize>, _, cx| {
            // the rows can be the ones of another day until the next frame
            let is_known = |row: &usize| this.rows.get(*row).is_some_and(|line| (*line as usize) < day.lines.len());
            range.filter(is_known).map(|row| this.render_line(&day, row, cx)).collect::<Vec<AnyElement>>()
        }));
        let page: Entity<Self> = cx.entity();
        div()
            .id("log-list")
            .relative()
            .size_full()
            .child(list.size_full().track_scroll(&self.scroll))
            .child(Scrollbar::vertical(&self.scroll))
            .context_menu(move |menu, _, cx| page.update(cx, |page, cx| page.menu(menu, cx)))
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let has_rows: bool = !self.rows.is_empty();
        let file: PathBuf = match &self.day {
            Some(day) => logs::file_of(&self.directory, day.date),
            None => self.directory.clone(),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                icon_button("copy-logs", "copy", tr("Copy all"), has_rows)
                    .when(has_rows, |button| button.on_click(cx.listener(|this, _, window, cx| this.copy_all(window, cx)))),
            )
            .child(button("open-logs", tr("Open folder")).outline().on_click(move |_, _, _| open_in_explorer(&file)))
    }
}

impl Render for LogsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list: AnyElement = match self.day.clone() {
            Some(day) => self.render_list(day, cx),
            None => empty_state(if self.read_task.is_some() { "" } else { tr("Nothing is written yet") }).into_any_element(),
        };
        let entry: Option<AnyElement> = match (&self.day, self.selected) {
            (Some(day), Some(selected)) if selected < day.lines.len() => Some(self.render_entry(day, selected, cx)),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(10.))
            // before the lines, which set it again
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                if this.pointed.take().is_some() {
                    cx.notify();
                }
            }))
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().rounded(CONTROL_RADIUS).bg(rgb(ISLAND)).child(list))
            .children(entry)
            .child(self.render_footer(cx))
    }
}
