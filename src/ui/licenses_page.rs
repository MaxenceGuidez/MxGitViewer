//! Page of the help with what the application is made of, and the license of each.

use super::theme::*;
use super::widgets::{copy, empty_state, selectable, small_button, text_link};
use crate::memory;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollHandle, ScrollStrategy, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rgb, uniform_list,
};
use gpui_component::scroll::Scrollbar;
use mx_git_viewer::language::{counted, tr};
use mx_git_viewer::licenses::{Library, Licenses};
use mx_git_viewer::logs::{self, Noted as _};
use std::ops::Range;
use std::sync::Arc;

pub struct LicensesPage {
    licenses: Option<Arc<Licenses>>,
    /// In lowercase.
    query: String,
    /// Libraries that the search finds.
    rows: Vec<usize>,
    selected: usize,
    scroll: UniformListScrollHandle,
    text_scroll: ScrollHandle,
    _read_task: Task<()>,
    _subscription: Subscription,
}

impl LicensesPage {
    pub fn new(query: &str, cx: &mut App) -> Entity<Self> {
        let query: String = query.to_owned();
        cx.new(|cx| {
            let read: Task<Option<Licenses>> = cx.background_executor().spawn(async {
                memory::on_own_thread(|| Licenses::read().noted("Cannot read the licenses").ok())
            });
            let read_task: Task<()> = cx.spawn(async move |this, cx| {
                let licenses: Option<Licenses> = read.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    this.licenses = licenses.map(Arc::new);
                    this.find(cx);
                });
            });
            Self {
                licenses: None,
                query,
                rows: Vec::new(),
                selected: 0,
                scroll: UniformListScrollHandle::new(),
                text_scroll: ScrollHandle::new(),
                _read_task: read_task,
                _subscription: cx.on_release(|this, cx| {
                    this.licenses = None;
                    cx.background_executor().spawn(async { memory::give_back() }).detach();
                }),
            }
        })
    }

    pub fn search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.query = query.to_owned();
        self.find(cx);
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let Some(licenses) = &self.licenses else { return };
        self.rows = (0..licenses.libraries.len()).filter(|index| licenses.libraries[*index].matches(&self.query)).collect();
        if !self.rows.contains(&self.selected) {
            self.selected = self.rows.first().copied().unwrap_or_default();
            self.text_scroll.set_offset(gpui::Point::default());
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn render_row(&self, index: usize, library: &Library, cx: &mut Context<Self>) -> Stateful<Div> {
        let Library { name, version, license, .. } = library;
        let is_selected: bool = self.selected == index;
        let picked: String = name.clone();
        div()
            .id(index)
            .flex()
            .items_center()
            .w_full()
            .h(ROW_HEIGHT)
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(4.))
            .when(is_selected, |row| row.bg(rgb(SELECTION)))
            .when(!is_selected, |row| row.hover(|style| style.bg(rgb(CONTROL_HOVER))))
            .child(div().flex_none().child(name.clone()))
            .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT_FAINT)).child(version.clone()))
            .child(div().flex_none().max_w(px(330.)).truncate().text_color(rgb(TEXT_DIM)).child(license.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                logs::action(format_args!("License of {picked}"));
                this.selected = index;
                this.text_scroll.set_offset(gpui::Point::default());
                cx.notify();
            }))
    }

    fn render_text(&self, licenses: &Licenses, library: &Library) -> Div {
        let text: String = licenses.text(library);
        let (copied, url): (String, String) = (text.clone(), library.url.clone());
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h(px(250.))
            .rounded(CONTROL_RADIUS)
            .bg(rgb(ISLAND))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(34.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .gap(px(8.))
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(library.name.clone()))
                    .child(div().flex_1())
                    .child(text_link("library-page", tr("Open its page")).on_click(move |_, _, cx| cx.open_url(&url)))
                    .child(
                        small_button("copy-license", "copy", tr("Copy"))
                            .on_click(move |_, window, cx| copy(copied.clone(), tr("License"), window, cx)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("license-text")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.text_scroll)
                            .px(px(12.))
                            .pb(px(10.))
                            .font_family(MONO_FONT)
                            .text_size(px(11.5))
                            .text_color(rgb(TEXT_DIM))
                            .child(selectable(("license", self.selected), text)),
                    )
                    .child(Scrollbar::vertical(&self.text_scroll)),
            )
    }
}

impl Render for LicensesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(licenses) = self.licenses.clone() else { return div().size_full() };
        let count: usize = licenses.libraries.len() - 1;
        let introduction: String = counted(
            count,
            "MxGitViewer is free and open source, and so is the work of others that it is made with. Thanks to them!",
            "MxGitViewer is free and open source, and so are the {count} works of others that it is made with. Thanks to them!",
        );
        let list: AnyElement = if self.rows.is_empty() {
            empty_state(tr("Nothing found")).into_any_element()
        } else {
            let shown: Arc<Licenses> = licenses.clone();
            let rows = cx.processor(move |this: &mut Self, range: Range<usize>, _, cx| {
                let known = range.filter_map(|row| this.rows.get(row).copied()).collect::<Vec<usize>>();
                known.into_iter().map(|index| this.render_row(index, &shown.libraries[index], cx)).collect::<Vec<Stateful<Div>>>()
            });
            div()
                .relative()
                .size_full()
                .p(px(4.))
                .child(uniform_list("licenses", self.rows.len(), rows).size_full().track_scroll(&self.scroll))
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element()
        };
        let text: Option<Div> = (!self.rows.is_empty()).then(|| self.render_text(&licenses, &licenses.libraries[self.selected]));
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(10.))
            .child(div().flex_none().text_color(rgb(TEXT_DIM)).child(introduction))
            .child(div().flex_1().min_h_0().w_full().overflow_hidden().rounded(CONTROL_RADIUS).bg(rgb(ISLAND)).child(list))
            .children(text)
    }
}
