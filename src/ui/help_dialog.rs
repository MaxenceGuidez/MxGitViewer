//! Tells what the icons and the colors stand for, with the drawings of the application itself.

use super::file_editor::paint_mark_sample;
use super::file_icons::{self, FileKind};
use super::graph_view::{NODE_RADIUS, paint_disc, paint_ring};
use super::paged_dialog;
use super::theme::*;
use super::widgets::{checkbox, empty_state, icon, ref_label};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, canvas, div, px, rgb, rgba, uniform_list,
};
use gpui_component::WindowExt as _;
use gpui_component::input::InputState;
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::line_changes::LineChangeKind;
use mx_git_viewer::git::status::ChangeKind;
use std::ops::Range;

/// File types side by side.
const COLUMNS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Branches,
    Colors,
    Files,
    Editor,
    Shortcuts,
}

/// What a line is about, as it looks in the application.
#[derive(Clone, Copy)]
enum Sample {
    /// Labels over each other.
    Refs(&'static [u32]),
    Icon(&'static str, u32),
    Commit,
    CurrentCommit,
    /// Color of the name of a file that changed.
    Change(ChangeKind),
    Text(u32),
    /// With its opacity.
    Background(u32),
    Mark(LineChangeKind),
    Guide,
    Box { is_checked: bool, is_partial: bool },
    Keys(&'static [&'static str]),
}

struct Topic {
    sample: Sample,
    name: &'static str,
    text: &'static str,
}

struct Section {
    title: &'static str,
    topics: &'static [Topic],
}

const fn topic(sample: Sample, name: &'static str, text: &'static str) -> Topic {
    Topic { sample, name, text }
}

const fn solid(color: u32) -> Sample {
    Sample::Background(color << 8 | 0xff)
}

const BRANCHES: &[Section] = &[
    Section {
        title: "Labels of a commit",
        topics: &[
            topic(Sample::Refs(&[YELLOW]), "HEAD", "Where you are: the next commit goes after this one"),
            topic(Sample::Refs(&[REF_GREEN]), "Local branch", "It is on this computer"),
            topic(Sample::Refs(&[PURPLE]), "Remote branch", "It is on the server, as it was when you last fetched"),
            topic(Sample::Refs(&[TAG_GREY]), "Tag or stash", "A name that stays on its commit, such as a version"),
            topic(
                Sample::Refs(&[PURPLE, REF_GREEN]),
                "Local and remote",
                "Both are on the same commit, there is nothing to pull or push",
            ),
            topic(Sample::Refs(&[PURPLE, REF_GREEN, YELLOW]), "Current and remote", "The same, for the branch you are on"),
        ],
    },
    Section {
        title: "Lists of branches",
        topics: &[
            topic(Sample::Icon("tag", YELLOW), "Current branch", "The one you are on"),
            topic(Sample::Icon("star", YELLOW), "Main branch", "The one named main or master, when you are on another"),
            topic(Sample::Icon("git-branch", TEXT_DIM), "Other branch", ""),
            topic(Sample::Icon("tag", TAG_GREY), "Tag", ""),
            topic(Sample::Icon("folder", FOLDER), "Folder", "Branches whose names start the same, such as feature/"),
        ],
    },
    Section {
        title: "Graph of the history",
        topics: &[
            topic(Sample::Commit, "Commit", "Lines lead to the ones it comes from. Their colors only tell the lines apart"),
            topic(
                Sample::CurrentCommit,
                "Where you are",
                "Uncommitted changes, or the current commit when there are none. Its message is in bold",
            ),
            topic(solid(IN_HEAD), "Blue row", "The current branch contains this commit"),
            topic(Sample::Text(TEXT_FAINT), "Faint message", "A merge, which joins two branches"),
        ],
    },
];

const COLORS: &[Section] = &[
    Section {
        title: "Text: name of a file",
        topics: &[
            topic(Sample::Text(TEXT), "Unchanged", "The same as in the last commit"),
            topic(Sample::Change(ChangeKind::Modified), "Modified", "Its content or its name changed"),
            topic(Sample::Change(ChangeKind::Added), "Added", "New, and already followed by Git"),
            topic(Sample::Change(ChangeKind::Untracked), "Untracked", "New, and not followed by Git yet"),
            topic(Sample::Change(ChangeKind::Deleted), "Deleted", "It is not there anymore"),
            topic(Sample::Change(ChangeKind::Conflicted), "Conflicted", "Both sides of a merge changed it, you have to choose"),
            topic(Sample::Text(IGNORED), "Ignored", "Git leaves it out, because of a .gitignore"),
        ],
    },
    Section {
        title: "Background: tabs, banners and rows",
        topics: &[
            topic(solid(ORANGE_ACTIVE), "Orange", "This file is outside of the repository"),
            topic(Sample::Background(BLUE_TINT), "Blue banner", "Both sides of the diff are the same"),
            topic(solid(IN_HEAD), "Dark blue", "In the history, the current branch contains this commit"),
            topic(solid(SELECTION), "Blue", "Selected"),
            topic(solid(SELECTION_INACTIVE), "Grey", "Selected, while you are working somewhere else"),
        ],
    },
    Section {
        title: "Background: lines of a diff",
        topics: &[
            topic(solid(DIFF_ADDED), "Green", "Added lines"),
            topic(solid(DIFF_REMOVED), "Red", "Removed lines"),
            topic(solid(DIFF_CHANGED), "Blue", "Changed lines"),
            topic(solid(DIFF_CHANGED_WORD), "Bright blue", "What changed in the line"),
            topic(solid(DIFF_EMPTY), "Grey", "The other side has lines that are not here"),
            topic(Sample::Background(DIFF_CHANGED << 8 | 0x80), "Paler", "Lines left out of the next commit"),
        ],
    },
    Section {
        title: "Background: search",
        topics: &[
            topic(solid(FOUND_CURRENT), "Blue", "The result you are on"),
            topic(solid(FOUND), "Grey", "Other results"),
        ],
    },
];

const EDITOR: &[Section] = &[
    Section {
        title: "Beside the line numbers",
        topics: &[
            topic(Sample::Mark(LineChangeKind::Added), "Added lines", "Click a mark to see the old lines or to bring them back"),
            topic(Sample::Mark(LineChangeKind::Modified), "Modified lines", ""),
            topic(Sample::Mark(LineChangeKind::Deleted), "Deleted lines", "They were between these two lines"),
            topic(Sample::Icon("chevron-down", TEXT_DIM), "Open block", "Click to fold it"),
            topic(Sample::Icon("chevron-right", TEXT_DIM), "Folded block", "Click to open it"),
            topic(Sample::Guide, "Vertical line", "Goes from the start to the end of a block"),
        ],
    },
    Section {
        title: "What goes into the next commit",
        topics: &[
            topic(Sample::Box { is_checked: true, is_partial: false }, "Checked", "All of it. In a diff, the large box is for the whole block"),
            topic(Sample::Box { is_checked: true, is_partial: true }, "Dash", "Only some of its lines"),
            topic(Sample::Box { is_checked: false, is_partial: false }, "Empty", "Nothing of it"),
        ],
    },
    Section {
        title: "Tabs",
        topics: &[
            topic(Sample::Icon("diff-arrows", TEXT_DIM), "Diff", "Tab that compares two versions of a file"),
            topic(Sample::Icon("view-editor", TEXT_DIM), "Editor", "Text of a file that also has a preview"),
            topic(Sample::Icon("view-split", TEXT_DIM), "Editor and preview", "Both, side by side"),
            topic(Sample::Icon("view-preview", TEXT_DIM), "Preview", "The page or the picture"),
        ],
    },
];

const SHORTCUTS: &[Section] = &[
    Section {
        title: "Everywhere",
        topics: &[
            topic(Sample::Keys(&["F1"]), "Help", ""),
            topic(Sample::Keys(&["Alt+1"]), "Files", "Show or hide them"),
            topic(Sample::Keys(&["Alt+0"]), "Changes", "Show or hide them"),
            topic(Sample::Keys(&["Alt+9"]), "History", "Show or hide it"),
            topic(Sample::Keys(&["Ctrl+P"]), "Find files", ""),
            topic(Sample::Keys(&["F5"]), "Refresh", ""),
            topic(Sample::Keys(&["Ctrl+Shift+M"]), "Switch interface", "Between the simple and the complete one"),
        ],
    },
    Section {
        title: "Open file or diff",
        topics: &[
            topic(Sample::Keys(&["Ctrl+F"]), "Search", "In the history when it has the focus, or when no file is open"),
            topic(Sample::Keys(&["F3", "Shift+F3"]), "Next or previous result", ""),
            topic(Sample::Keys(&["Ctrl+R"]), "Replace", ""),
            topic(Sample::Keys(&["Ctrl+S"]), "Save now", "Edits are saved by themselves after a short pause"),
            topic(Sample::Keys(&["Ctrl+W"]), "Close", "A middle click on a tab closes it too"),
        ],
    },
    Section {
        title: "Files, changes and history",
        topics: &[
            topic(Sample::Keys(&["F2"]), "Rename", "In the files"),
            topic(Sample::Keys(&["Delete"]), "Delete", "In the files. They go to the recycle bin"),
            topic(Sample::Keys(&["Ctrl+C", "Ctrl+X", "Ctrl+V"]), "Copy, cut or paste", "In the files, also from and to the Explorer"),
            topic(Sample::Keys(&["Ctrl+Enter"]), "Commit", "From the message"),
            topic(Sample::Keys(&["Enter"]), "Open the change", "In the history of a file"),
        ],
    },
];

impl Page {
    const ALL: [Self; 5] = [Self::Branches, Self::Colors, Self::Files, Self::Editor, Self::Shortcuts];

    fn name(self) -> &'static str {
        match self {
            Self::Branches => "Branches and history",
            Self::Colors => "Colors",
            Self::Files => "File types",
            Self::Editor => "Editor and diffs",
            Self::Shortcuts => "Shortcuts",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Branches => "git-branch",
            Self::Colors => "palette",
            Self::Files => "files",
            Self::Editor => "square-pen",
            Self::Shortcuts => "keyboard",
        }
    }

    fn sections(self) -> &'static [Section] {
        match self {
            Self::Branches => BRANCHES,
            Self::Colors => COLORS,
            Self::Files => &[],
            Self::Editor => EDITOR,
            Self::Shortcuts => SHORTCUTS,
        }
    }

    /// Width of the samples.
    fn sample_width(self) -> Pixels {
        if self == Self::Shortcuts { px(190.) } else { px(90.) }
    }
}

impl Section {
    /// Topics that a search in lowercase finds. The title counts for all of them.
    fn matching(&self, query: &str) -> Vec<&'static Topic> {
        let title: String = self.title.to_lowercase();
        self.topics.iter().filter(|topic| topic.matches(&title, query)).collect()
    }
}

impl Topic {
    fn matches(&self, title: &str, query: &str) -> bool {
        let keys: &[&str] = if let Sample::Keys(keys) = self.sample { keys } else { &[] };
        let words: String = format!("{title} {} {} {}", self.name, self.text, keys.join(" ")).to_lowercase();
        query.split_whitespace().all(|word| words.contains(word))
    }
}

pub struct HelpDialog {
    search: Entity<InputState>,
    /// What is searched, in lowercase.
    query: String,
    page: Page,
    /// File types that the search finds, the closest ones first.
    kinds: Vec<&'static FileKind>,
    scroll: UniformListScrollHandle,
    page_scroll: ScrollHandle,
    _subscription: Subscription,
}

impl HelpDialog {
    pub fn open(window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) { return; }
        let dialog: Entity<Self> = cx.new(|cx| {
            let search: Entity<InputState> = cx.new(|cx| InputState::new(window, cx).placeholder("Search help"));
            let subscription: Subscription = cx.observe(&search, |this: &mut Self, search, cx| {
                let query: String = search.read(cx).value().to_lowercase();
                // the blinking cursor of the field notifies too
                if this.query == query { return; }
                this.kinds = file_icons::search(&query);
                this.query = query;
                this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                this.page_scroll.set_offset(Point::default());
                cx.notify();
            });
            Self {
                search,
                query: String::new(),
                page: Page::Branches,
                kinds: file_icons::search(""),
                scroll: UniformListScrollHandle::new(),
                page_scroll: ScrollHandle::new(),
                _subscription: subscription,
            }
        });
        paged_dialog::open("Help", dialog, window, cx);
    }

    fn render_kinds(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows: usize = self.kinds.len().div_ceil(COLUMNS);
        let list = uniform_list("file-types", rows, cx.processor(|this, range: Range<usize>, _, _| {
            range
                .map(|row| {
                    let first: usize = row * COLUMNS;
                    let kinds: &[&FileKind] = &this.kinds[first..this.kinds.len().min(first + COLUMNS)];
                    div().flex().w_full().pr(px(14.)).gap(px(20.)).children((0..COLUMNS).map(|column| {
                        let cell: Div = div().flex_1().min_w_0();
                        match kinds.get(column) {
                            Some(kind) => cell.child(render_kind(first + column, kind)),
                            None => cell,
                        }
                    }))
                })
                .collect::<Vec<Div>>()
        }));
        div()
            .relative()
            .size_full()
            .child(list.size_full().track_scroll(&self.scroll))
            .child(Scrollbar::vertical(&self.scroll))
            .into_any_element()
    }
}

fn render_kind(index: usize, kind: &'static FileKind) -> impl IntoElement {
    let names: SharedString = kind.names.clone();
    div()
        .id(("file-type", index))
        .flex()
        .items_center()
        .h(CONTROL_HEIGHT)
        .gap(px(10.))
        .child(kind.icon())
        .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_DIM)).child(names.clone()))
        .tooltip(move |window, cx| {
            let names: SharedString = names.clone();
            Tooltip::element(move |_, _| div().max_w(px(420.)).child(names.clone())).build(window, cx)
        })
}

fn render_sample(sample: Sample, index: usize) -> AnyElement {
    let name = |color: gpui::Rgba| div().text_color(color).child("file.txt");
    let node = |is_ring: bool| {
        let paint = move |bounds: gpui::Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let color: Hsla = lane_color(0);
            match is_ring {
                true => paint_ring(bounds.center(), color, window),
                false => paint_disc(bounds.center(), NODE_RADIUS, color, window),
            }
        };
        canvas(|_, _, _| (), paint).size(px(20.)).into_any_element()
    };
    match sample {
        Sample::Refs(colors) => ref_label(colors.iter().copied(), "").into_any_element(),
        Sample::Icon(glyph, color) => icon(glyph, px(15.), rgb(color)).into_any_element(),
        Sample::Commit => node(false),
        Sample::CurrentCommit => node(true),
        Sample::Change(kind) => name(change_color(kind)).into_any_element(),
        Sample::Text(color) => name(rgb(color)).into_any_element(),
        Sample::Background(color) => {
            // most of them are over the background of the panels
            let color: gpui::Rgba = rgb(ISLAND).blend(rgba(color));
            div().w(px(66.)).h(px(20.)).rounded(px(4.)).bg(color).into_any_element()
        }
        Sample::Mark(kind) => {
            canvas(|_, _, _| (), move |bounds, (), window, _| paint_mark_sample(kind, bounds, window))
                .w(px(10.))
                .h(px(20.))
                .into_any_element()
        }
        Sample::Guide => div().ml(px(2.)).w(px(1.)).h(px(20.)).bg(rgb(TEXT_FAINT)).into_any_element(),
        Sample::Box { is_checked, is_partial } => {
            checkbox(("help-box", index), is_checked, is_partial).into_any_element()
        }
        Sample::Keys(keys) => div()
            .flex()
            .gap(px(5.))
            .children(keys.iter().map(|key| {
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(rgb(CONTROL_HOVER))
                    .text_size(SMALL_FONT_SIZE)
                    .child(*key)
            }))
            .into_any_element(),
    }
}

fn render_page(page: Page, query: &str, scroll: &ScrollHandle) -> AnyElement {
    let sections = page.sections().iter().filter_map(|section| {
        let topics: Vec<&Topic> = section.matching(query);
        if topics.is_empty() { return None; }
        let rows = topics.into_iter().enumerate().map(|(index, topic)| {
            div()
                .flex()
                .items_center()
                .min_h(px(26.))
                .gap(px(12.))
                .child(div().flex().flex_none().items_center().w(page.sample_width()).child(render_sample(topic.sample, index)))
                .child(div().flex_none().w(px(160.)).child(topic.name))
                .child(div().flex_1().min_w_0().text_color(rgb(TEXT_DIM)).child(topic.text))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().pb(px(5.)).font_weight(gpui::FontWeight::SEMIBOLD).child(section.title))
                .children(rows),
        )
    });
    let content = div()
        .id(page.name())
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .pr(px(14.))
        .gap(px(20.))
        .children(sections);
    div().relative().size_full().child(content).child(Scrollbar::vertical(scroll)).into_any_element()
}

impl Render for HelpDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query: &str = &self.query;
        let has_results = |page: &Page| match page {
            Page::Files => !self.kinds.is_empty(),
            page => page.sections().iter().any(|section| !section.matching(query).is_empty()),
        };
        let found: Vec<Page> = Page::ALL.into_iter().filter(has_results).collect();
        // the search leads to the first page it finds
        if let (false, Some(first)) = (found.contains(&self.page), found.first()) {
            self.page = *first;
        }
        let content: AnyElement = match self.page {
            _ if found.is_empty() => empty_state("Nothing found").into_any_element(),
            Page::Files => self.render_kinds(cx),
            page => render_page(page, &query, &self.page_scroll),
        };
        let entries: Vec<AnyElement> = found
            .into_iter()
            .map(|page| {
                paged_dialog::entry(page.name(), page.icon(), page == self.page)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        this.page_scroll.set_offset(Point::default());
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        paged_dialog::render(&self.search, entries, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_found_by_their_section_and_words() {
        let found = |query: &str| COLORS.iter().map(|section| section.matching(query).len()).sum::<usize>();
        assert_eq!(found(""), COLORS.iter().map(|section| section.topics.len()).sum::<usize>());
        assert_eq!(found("gitignore"), 1);
        assert_eq!(found("diff green"), 1);
        assert_eq!(found("nothing like this"), 0);
        assert_eq!(SHORTCUTS[1].matching("shift+f3").len(), 1);
    }
}
