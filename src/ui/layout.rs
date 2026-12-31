use super::motion;
use super::theme::*;
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Div, DragMoveEvent, Global, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use mx_git_viewer::language::Language;
use mx_git_viewer::settings::{Appearance, Interface, Layout, Zone};

/// Space between two panels, which is also what moves their border.
pub const GAP: f32 = 6.;
/// Kept free for the open files when columns are wide.
const VIEWER_MIN_WIDTH: f32 = 320.;
const LOG_MIN_WIDTH: f32 = 340.;
/// Under this, branches go above the log and the details of a commit below.
const HISTORY_MIN_WIDTH: f32 = 620.;

/// Arrangement of the repository in front, or of all of them.
pub struct SharedLayout {
    chosen: Layout,
    /// The one on screen, without the options that the simple interface hides.
    shown: Layout,
    appearance: Appearance,
}

impl SharedLayout {
    pub fn new(chosen: Layout, appearance: Appearance) -> Self {
        let shown: Layout = if appearance.interface == Interface::Simple { chosen.simplified() } else { chosen.clone() };
        Self { chosen, shown, appearance }
    }
}

impl Global for SharedLayout {}

/// Set each time the user picks another language, for what keeps its texts.
pub struct LanguageChanged;

impl Global for LanguageChanged {}

pub fn layout(cx: &App) -> &Layout {
    &cx.global::<SharedLayout>().shown
}

/// Arrangement to save, whatever the simple interface hides of it.
pub fn chosen_layout(cx: &App) -> &Layout {
    &cx.global::<SharedLayout>().chosen
}

pub fn appearance(cx: &App) -> Appearance {
    cx.global::<SharedLayout>().appearance
}

pub fn is_simple(cx: &App) -> bool {
    appearance(cx).interface == Interface::Simple
}

pub fn is_expert(cx: &App) -> bool {
    appearance(cx).interface == Interface::Expert
}

pub fn update_layout(cx: &mut App, update: impl FnOnce(&mut Layout)) {
    cx.update_global::<SharedLayout, ()>(|shared, _| {
        update(&mut shared.chosen);
        *shared = SharedLayout::new(shared.chosen.clone(), shared.appearance);
    });
}

pub fn update_appearance(cx: &mut App, update: impl FnOnce(&mut Appearance)) {
    let before: Language = appearance(cx).language;
    cx.update_global::<SharedLayout, ()>(|shared, _| {
        update(&mut shared.appearance);
        *shared = SharedLayout::new(shared.chosen.clone(), shared.appearance);
    });
    motion::apply(appearance(cx).animations, cx);
    super::scale::apply(appearance(cx).scale);
    super::theme::apply(appearance(cx).theme, cx);
    let language: Language = appearance(cx).language;
    if language != before {
        language.apply();
        cx.set_global(LanguageChanged);
        cx.refresh_windows();
    }
}

/// Border that can be dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divider {
    /// Between a panel and the open files.
    Zone(Zone),
    Branches,
    Details,
    /// Same ones in a history shown in a column.
    BranchesAbove,
    DetailsBelow,
    /// Between the changes and the commit message on their right.
    Message,
    /// Same one with the message under the changes.
    MessageBelow,
    /// Between the files of a commit and its message.
    Information,
}

impl Divider {
    /// Moves the border by a distance, starting from the size it had when the drag began.
    /// `extent` is the size that shares are a part of.
    fn apply(self, layout: &mut Layout, start: f32, distance: Point<f32>, extent: f32) {
        let part: Point<f32> = distance.map(|distance| distance / extent.max(1.));
        match self {
            Self::Zone(Zone::LeftTop) => layout.left_width = (start + distance.x).clamp(200., 1200.),
            Self::Zone(Zone::RightTop) => layout.right_width = (start - distance.x).clamp(200., 1200.),
            Self::Zone(Zone::LeftBottom) => {
                layout.bottom_share = (start - part.y).clamp(0.15, 0.85);
            }
            Self::Branches => layout.branches_width = (start + distance.x).clamp(130., 500.),
            Self::Details => layout.details_width = (start - distance.x).clamp(180., 700.),
            Self::BranchesAbove => layout.branches_share = (start + part.y).clamp(0.1, 0.45),
            Self::DetailsBelow => layout.details_share = (start - part.y).clamp(0.1, 0.5),
            Self::Message => layout.message_share = (start - part.x).clamp(0.2, 0.75),
            Self::MessageBelow => layout.message_height_share = (start - part.y).clamp(0.1, 0.85),
            Self::Information => layout.information_share = (start - part.y).clamp(0.1, 0.85),
        }
    }
}

/// Value carried while a border is dragged.
pub struct DraggedDivider(Divider);

impl Render for DraggedDivider {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Resize {
    divider: Divider,
    origin: Point<Pixels>,
    start: f32,
    extent: f32,
}

impl Resize {
    pub fn follow(self, event: &DragMoveEvent<DraggedDivider>, cx: &mut App) {
        // several views listen, each one to its own borders
        if event.drag(cx).0 != self.divider { return; }
        let distance: Point<f32> = (event.event.position - self.origin).map(f32::from);
        update_layout(cx, |layout| self.divider.apply(layout, self.start, distance, self.extent));
    }
}

/// Draggable border. `size` is the one on screen, which a narrow window can make smaller than the saved one.
/// `extent` is what it is a part of, for the borders saved as a share.
pub fn divider<T: 'static>(
    divider: Divider,
    size: f32,
    extent: f32,
    cx: &mut Context<T>,
    begin: fn(&mut T, Resize),
) -> Stateful<Div> {
    let handle: Stateful<Div> = div()
        .id(gpui::SharedString::from(format!("{divider:?}")))
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, _| {
            begin(this, Resize { divider, origin: event.position, start: size, extent });
        }))
        .on_drag(DraggedDivider(divider), move |_, _, _, cx| cx.new(|_| DraggedDivider(divider)))
        .rounded_full()
        .hover(|style| style.bg(rgb(CONTROL_BORDER)));
    match divider {
        Divider::Zone(Zone::LeftBottom)
        | Divider::BranchesAbove
        | Divider::DetailsBelow
        | Divider::MessageBelow
        | Divider::Information => handle.h(px(GAP)).w_full().cursor_row_resize(),
        _ => handle.w(px(GAP)).h_full().cursor_col_resize(),
    }
}

/// Widths of the left and right columns, reduced together when the window is too narrow for them.
pub fn column_widths(layout: &Layout, available: f32) -> (f32, f32) {
    let width = |zone: Zone, width: f32| if layout.shown_in(zone).is_some() { width } else { 0. };
    let (left, right): (f32, f32) =
        (width(Zone::LeftTop, layout.left_width), width(Zone::RightTop, layout.right_width));
    let factor: f32 = ((available - VIEWER_MIN_WIDTH).max(0.) / (left + right).max(1.)).min(1.);
    ((left * factor).round(), (right * factor).round())
}

/// Widths of the branches and of the commit details in a history that wide. None when it is a narrow column.
/// `part` is the one of the branches on screen, while they slide.
pub fn history_widths(layout: &Layout, available: f32, part: f32) -> Option<(f32, f32)> {
    if available < HISTORY_MIN_WIDTH { return None; }
    let branches: f32 = layout.branches_width * part;
    let factor: f32 = ((available - LOG_MIN_WIDTH) / (branches + layout.details_width)).min(1.);
    Some(((branches * factor).round(), (layout.details_width * factor).round()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mx_git_viewer::settings::Panel;

    #[test]
    fn columns_shrink_to_leave_room_for_the_open_files() {
        let mut layout: Layout = Layout::default();
        assert_eq!(column_widths(&layout, 1500.), (350., 0.));
        layout.move_panel(Panel::History, Zone::RightTop, None);
        assert_eq!(column_widths(&layout, 1500.), (350., 0.));
        layout.set_open(Panel::History, true);
        assert_eq!(column_widths(&layout, 1500.), (350., 350.));
        assert_eq!(column_widths(&layout, 670.), (175., 175.));
        assert_eq!(history_widths(&layout, 1000., 1.), Some((210., 290.)));
        assert_eq!(history_widths(&layout, 640., 1.), Some((126., 174.)));
        assert_eq!(history_widths(&layout, 350., 1.), None);
    }

    #[test]
    fn borders_follow_the_mouse_on_every_side() {
        let mut layout: Layout = Layout::default();
        let moved: Point<f32> = Point { x: 30., y: 90. };
        Divider::Zone(Zone::LeftTop).apply(&mut layout, 350., moved, 900.);
        Divider::Zone(Zone::RightTop).apply(&mut layout, 350., moved, 900.);
        Divider::Zone(Zone::LeftBottom).apply(&mut layout, 0.5, moved, 900.);
        assert_eq!((layout.left_width, layout.right_width, layout.bottom_share), (380., 320., 0.4));
        Divider::BranchesAbove.apply(&mut layout, 0.25, moved, 900.);
        Divider::DetailsBelow.apply(&mut layout, 0.4, moved, 900.);
        Divider::Message.apply(&mut layout, 0.4, moved, 300.);
        assert_eq!((layout.branches_share, layout.details_share, layout.message_share), (0.35, 0.3, 0.3));
        Divider::MessageBelow.apply(&mut layout, 0.4, moved, 900.);
        Divider::Information.apply(&mut layout, 0.15, moved, 900.);
        assert_eq!((layout.message_height_share, layout.information_share), (0.3, 0.1));
    }
}
