use super::motion::{Measure, Slide, unfolding};
use super::theme::*;
use super::widgets::{Presence, icon, menu_button};
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder as _, px, rgb, rgba, size,
};
use gpui_component::popover::Popover;
use mx_git_viewer::language::tr;
use mx_git_viewer::logs;
use std::cell::Cell;
use std::rc::Rc;

/// Width of the shade that tabs disappear in.
const SHADE_WIDTH: Pixels = px(28.);
const SCROLLBAR_HEIGHT: Pixels = px(2.);
/// Between two tabs.
const GAP: Pixels = px(4.);

/// Row of tabs that scrolls when there is no room for all of them. `T` is the view that owns the tabs.
pub struct TabStrip<T> {
    scroll: ScrollHandle,
    /// Tab to bring into sight, once the next frame tells where it is.
    wanted: Rc<Cell<Option<usize>>>,
    /// Room of the row in the last frame.
    room: Rc<Cell<Pixels>>,
    /// Some tabs are out of sight.
    is_overflowing: bool,
    /// The list of tabs out of sight is open.
    is_listing: bool,
    /// Tab that comes, or places of the ones that left.
    change: Option<Change>,
    measure: Measure,
    /// Mouse over the row.
    presence: Presence,
    behavior: Behavior<T>,
}

struct Change {
    what: What,
    slide: Slide,
}

enum What {
    Opened(usize),
    /// Where each tab was, in order, with its width.
    Closed(Vec<(usize, Pixels)>),
}

/// What the row needs to know about its view.
pub struct Behavior<T> {
    /// Tells rows apart.
    pub id: &'static str,
    /// Color behind the tabs, that they fade into.
    pub background: u32,
    pub strip: fn(&mut T) -> &mut TabStrip<T>,
    /// A tab in the list of the ones out of sight.
    pub describe: fn(&T, usize, &App) -> AnyElement,
    pub activate: fn(&mut T, usize, &mut Window, &mut Context<T>),
}

impl<T> Clone for Behavior<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Behavior<T> {}

impl<T: 'static> TabStrip<T> {
    pub fn new(behavior: Behavior<T>) -> Self {
        Self {
            scroll: ScrollHandle::new(),
            wanted: Rc::default(),
            room: Rc::default(),
            is_overflowing: false,
            is_listing: false,
            change: None,
            measure: Measure::default(),
            presence: Presence::default(),
            behavior,
        }
    }

    /// Brings a tab into sight.
    pub fn show(&self, index: usize) {
        self.wanted.set(Some(index));
    }

    /// Makes a new tab grow into its place.
    pub fn opened(&mut self, index: usize) {
        self.measure = Measure::default();
        self.change = Some(Change { what: What::Opened(index), slide: Slide::new(false) });
    }

    /// Lets the others take the place of the tabs that leave, given in order. Their places are the ones of the last frame.
    pub fn closed(&mut self, indices: impl IntoIterator<Item = usize>) {
        let places: Vec<(usize, Pixels)> = indices
            .into_iter()
            .filter_map(|index| Some((index, self.scroll.bounds_for_item(index)?.size.width)))
            .collect();
        self.change = Some(Change { what: What::Closed(places), slide: Slide::new(true) });
    }

    /// Changes the size of the tab that comes, or of the room that one left.
    fn follow_change(&self, tabs: &mut Vec<AnyElement>, active: usize, window: &Window, cx: &App) {
        let Some(Change { what, slide }) = &self.change else { return };
        let is_opening: bool = matches!(what, What::Opened(_));
        let part: f32 = slide.toward(is_opening, window, cx);
        if part == if is_opening { 1. } else { 0. } { return; }
        // a tab that grows can go out of sight
        self.wanted.set(Some(active));
        match what {
            What::Closed(places) => {
                for (order, &(index, width)) in places.iter().enumerate() {
                    let leaving: Div = div()
                        .flex_none()
                        .w(width * part)
                        .h(CONTROL_HEIGHT)
                        .rounded(CONTROL_RADIUS)
                        .bg(rgb(CONTROL_HOVER))
                        .opacity(part);
                    // its gap shrinks along with it, without ever going out of the row, which would scroll
                    let gap: Pixels = -GAP * (1. - part);
                    let leaving: Div = if order == index { leaving.mr(gap) } else { leaving.ml(gap) };
                    tabs.insert(index.min(tabs.len()), leaving.into_any_element());
                }
            }
            What::Opened(index) if *index < tabs.len() => {
                let tab: AnyElement = std::mem::replace(&mut tabs[*index], div().into_any_element());
                tabs[*index] = self.measure.widen(part, tab).into_any_element();
            }
            What::Opened(_) => {}
        }
    }

    /// Takes the room it is given, or as much as the tabs need when nothing makes it grow.
    pub fn render(&self, mut tabs: Vec<AnyElement>, active: usize, window: &Window, cx: &mut Context<T>) -> Div {
        self.follow_change(&mut tabs, active, window, cx);
        let get: fn(&mut T) -> &mut Self = self.behavior.strip;
        div()
            .relative()
            .flex()
            .min_w_0()
            .h_full()
            .child(
                div()
                    .id(self.behavior.id)
                    .flex()
                    .flex_initial()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(GAP)
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(tabs),
            )
            .child(self.render_shades(active, cx))
            .children(self.presence.reveal(self.render_scrollbar(), window))
            .child(self.presence.watch(cx.weak_entity(), move |view: &mut T| &mut get(view).presence))
    }

    /// Button listing the tabs out of sight, when there are some.
    pub fn render_hidden_tabs(&self, count: usize, cx: &mut Context<T>) -> Option<AnyElement> {
        if !self.is_overflowing { return None; }
        let behavior: Behavior<T> = self.behavior;
        let view: Entity<T> = cx.entity();
        Some(
            Popover::new((behavior.id, 1usize))
                .trigger(
                    menu_button((behavior.id, 0usize), icon("chevron-down", px(15.), rgb(TEXT))).tooltip(tr("Show hidden tabs")),
                )
                .anchor(gpui::Anchor::TopRight)
                .open(self.is_listing)
                .on_open_change(cx.listener(move |view, is_open: &bool, _, cx| {
                    logs::action(if *is_open { "Open the hidden tabs" } else { "Close the hidden tabs" });
                    (behavior.strip)(view).is_listing = *is_open;
                    cx.notify();
                }))
                .p(px(6.))
                // made again on every frame, so that it follows the row while it scrolls
                .content(move |_, window, cx| {
                    let list: AnyElement = view.update(cx, |view, cx| Self::render_list(view, count, behavior, cx));
                    unfolding("hidden-tabs-menu", list, window, cx)
                })
                .into_any_element(),
        )
    }

    /// Tabs cut off on the left and on the right.
    fn hidden_tabs(&self, count: usize) -> [Vec<usize>; 2] {
        let area: Bounds<Pixels> = self.scroll.bounds();
        let offset: Pixels = self.scroll.offset().x;
        let bounds = |index: &usize| self.scroll.bounds_for_item(*index);
        let is_left = |index: &usize| bounds(index).is_some_and(|tab| tab.left() + offset < area.left() - px(1.));
        let is_right = |index: &usize| bounds(index).is_some_and(|tab| tab.right() + offset > area.right() + px(1.));
        let left: Vec<usize> = (0..count).filter(is_left).collect();
        let right: Vec<usize> = (0..count).filter(|index| is_right(index) && !is_left(index)).collect();
        [left, right]
    }

    fn render_list(view: &mut T, count: usize, behavior: Behavior<T>, cx: &mut Context<T>) -> AnyElement {
        let [left, right] = (behavior.strip)(view).hidden_tabs(count);
        let has_both: bool = !left.is_empty() && !right.is_empty();
        let mut row = |index: usize| {
            div()
                .id(("hidden-tab", index))
                .flex()
                .flex_none()
                .items_center()
                .h(CONTROL_HEIGHT)
                .px(px(8.))
                .gap(px(7.))
                .rounded(px(5.))
                .hover(|style| style.bg(rgb(CONTROL_HOVER)))
                .child((behavior.describe)(view, index, cx))
                .on_click(cx.listener(move |view, _, window, cx| {
                    (behavior.strip)(view).is_listing = false;
                    (behavior.activate)(view, index, window, cx);
                }))
                .into_any_element()
        };
        let left: Vec<AnyElement> = left.into_iter().map(&mut row).collect();
        let right: Vec<AnyElement> = right.into_iter().map(&mut row).collect();
        div()
            .id("hidden-list")
            .flex()
            .flex_col()
            .w(px(280.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .children(left)
            .when(has_both, |list| list.child(div().flex_none().h(px(1.)).my(px(5.)).bg(rgb(CONTROL_BORDER))))
            .children(right)
            .into_any_element()
    }

    /// Thin bar above the tabs, telling where the ones on screen are.
    fn render_scrollbar(&self) -> Div {
        let scroll: ScrollHandle = self.scroll.clone();
        let bar = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let (limit, hidden): (Pixels, Pixels) = (scroll.max_offset().x, -scroll.offset().x);
                if limit <= px(0.) { return; }
                let width: Pixels = bounds.size.width;
                let factor: f32 = width / (width + limit);
                let thumb: Bounds<Pixels> = Bounds::new(
                    point(bounds.left() + hidden * factor, bounds.top()),
                    size(width * factor, SCROLLBAR_HEIGHT),
                );
                window.paint_quad(fill(thumb, rgb(0x4b4d52)));
            },
        );
        div().absolute().inset_0().child(bar.size_full())
    }

    fn render_shades(&self, active: usize, cx: &mut Context<T>) -> impl IntoElement + use<T> {
        let (scroll, measured): (ScrollHandle, ScrollHandle) = (self.scroll.clone(), self.scroll.clone());
        let (wanted, room): (Rc<Cell<Option<usize>>>, Rc<Cell<Pixels>>) = (self.wanted.clone(), self.room.clone());
        let was_overflowing: bool = self.is_overflowing;
        let Behavior { strip, background, .. } = self.behavior;
        let view: gpui::WeakEntity<T> = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                if room.replace(bounds.size.width) != bounds.size.width {
                    wanted.set(Some(active));
                }
                // sizes are only known once the tabs are laid out
                let is_overflowing: bool = measured.max_offset().x > px(0.);
                let has_moved: bool = wanted.take().is_some_and(|index| bring(&measured, index));
                if is_overflowing == was_overflowing && !has_moved { return; }
                window.defer(cx, move |_, cx| {
                    let _ = view.update(cx, |view, cx| {
                        let strip: &mut Self = strip(view);
                        if strip.is_overflowing != is_overflowing {
                            strip.is_overflowing = is_overflowing;
                            // the button of the list takes some room
                            strip.show(active);
                        }
                        cx.notify();
                    });
                });
            },
            move |bounds, (), window, _| {
                let (limit, hidden): (Pixels, Pixels) = (scroll.max_offset().x, -scroll.offset().x);
                if limit <= px(0.) { return; }
                let shade = |left: Pixels| Bounds::new(point(left, bounds.top()), size(SHADE_WIDTH, bounds.size.height));
                let (solid, clear) = (rgb(background), rgba(background << 8));
                if hidden > px(0.) {
                    let fade = linear_gradient(90., linear_color_stop(solid, 0.), linear_color_stop(clear, 1.));
                    window.paint_quad(fill(shade(bounds.left()), fade));
                }
                if hidden < limit {
                    let fade = linear_gradient(90., linear_color_stop(clear, 0.), linear_color_stop(solid, 1.));
                    window.paint_quad(fill(shade(bounds.right() - SHADE_WIDTH), fade));
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

/// Moves an item of a list. Returns where the active one is afterwards.
pub fn move_item<T>(items: &mut Vec<T>, active: usize, from: usize, to: usize) -> usize {
    if from >= items.len() || to >= items.len() { return active; }
    let item: T = items.remove(from);
    items.insert(to, item);
    match active {
        active if active == from => to,
        active if from < active && active <= to => active - 1,
        active if to <= active && active < from => active + 1,
        active => active,
    }
}

/// Moves the row just enough to get a tab out of the shades. Tells whether it had to.
fn bring(scroll: &ScrollHandle, index: usize) -> bool {
    let Some(tab) = scroll.bounds_for_item(index) else { return false };
    let (area, offset): (Bounds<Pixels>, gpui::Point<Pixels>) = (scroll.bounds(), scroll.offset());
    let left: Pixels = area.left() + SHADE_WIDTH - tab.left();
    let right: Pixels = area.right() - SHADE_WIDTH - tab.right();
    // the start wins when the tab is wider than the row
    let x: Pixels = offset.x.min(right).max(left).clamp(-scroll.max_offset().x, px(0.));
    if x == offset.x { return false; }
    scroll.set_offset(point(x, offset.y));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_tab_stays_active_when_tabs_move() {
        for active in 0..4 {
            for (from, to) in (0..4).flat_map(|from| (0..4).map(move |to| (from, to))) {
                let mut tabs: Vec<usize> = vec![0, 1, 2, 3];
                let moved: usize = move_item(&mut tabs, active, from, to);
                assert_eq!(tabs[moved], active, "{active} after {from} to {to}");
                assert_eq!(tabs[to], from);
            }
        }
    }
}
