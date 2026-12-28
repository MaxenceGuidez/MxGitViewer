use super::theme::*;
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Div, Global, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use mx_git_viewer::settings::{Layout, Zone};

/// Space between two panels, which is also what moves their border.
pub const GAP: f32 = 6.;
/// Kept free for the open files when columns are wide.
const VIEWER_MIN_WIDTH: f32 = 320.;
const LOG_MIN_WIDTH: f32 = 340.;
/// Under this, the details of a commit go below the log and branches are left out.
const HISTORY_MIN_WIDTH: f32 = 620.;

/// Layout shared by every repository, so that switching between them moves nothing.
pub struct SharedLayout(pub Layout);

impl Global for SharedLayout {}

pub fn layout(cx: &App) -> &Layout {
    &cx.global::<SharedLayout>().0
}

pub fn update_layout(cx: &mut App, update: impl FnOnce(&mut Layout)) {
    cx.update_global::<SharedLayout, ()>(|shared, _| update(&mut shared.0));
}

/// Border that can be dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divider {
    /// Between a panel and the open files.
    Zone(Zone),
    Branches,
    Details,
}

impl Divider {
    /// Moves the border by a distance, starting from the size it had when the drag began.
    fn apply(self, layout: &mut Layout, start: f32, distance: Point<f32>, height: f32) {
        match self {
            Self::Zone(Zone::LeftTop) => layout.left_width = (start + distance.x).clamp(200., 1200.),
            Self::Zone(Zone::RightTop) => layout.right_width = (start - distance.x).clamp(200., 1200.),
            Self::Zone(Zone::LeftBottom) => {
                layout.bottom_share = (start - distance.y / height.max(1.)).clamp(0.15, 0.85);
            }
            Self::Branches => layout.branches_width = (start + distance.x).clamp(130., 500.),
            Self::Details => layout.details_width = (start - distance.x).clamp(180., 700.),
        }
    }
}

/// Value carried while a border is dragged.
pub struct DraggedDivider;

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
}

impl Resize {
    pub fn follow(self, position: Point<Pixels>, height: f32, cx: &mut App) {
        let distance: Point<f32> = (position - self.origin).map(f32::from);
        update_layout(cx, |layout| self.divider.apply(layout, self.start, distance, height));
    }
}

/// Draggable border. `size` is the one on screen, which a narrow window can make smaller than the saved one.
pub fn divider<T: 'static>(
    divider: Divider,
    size: f32,
    cx: &mut Context<T>,
    begin: fn(&mut T, Resize),
) -> Stateful<Div> {
    let handle: Stateful<Div> = div()
        .id(gpui::SharedString::from(format!("{divider:?}")))
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, _| {
            begin(this, Resize { divider, origin: event.position, start: size });
        }))
        .on_drag(DraggedDivider, |_, _, _, cx| cx.new(|_| DraggedDivider))
        .hover(|style| style.bg(rgb(CONTROL_BORDER)));
    match divider {
        Divider::Zone(Zone::LeftBottom) => handle.h(px(GAP)).w_full().cursor_row_resize(),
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
pub fn history_widths(layout: &Layout, available: f32) -> Option<(f32, f32)> {
    if available < HISTORY_MIN_WIDTH { return None; }
    let branches: f32 = if layout.has_branches { layout.branches_width } else { 0. };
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
        assert_eq!(column_widths(&layout, 1500.), (350., 350.));
        assert_eq!(column_widths(&layout, 670.), (175., 175.));
        assert_eq!(history_widths(&layout, 1000.), Some((210., 290.)));
        assert_eq!(history_widths(&layout, 640.), Some((126., 174.)));
        assert_eq!(history_widths(&layout, 350.), None);
    }

    #[test]
    fn borders_follow_the_mouse_on_every_side() {
        let mut layout: Layout = Layout::default();
        let moved: Point<f32> = Point { x: 30., y: 90. };
        Divider::Zone(Zone::LeftTop).apply(&mut layout, 350., moved, 900.);
        Divider::Zone(Zone::RightTop).apply(&mut layout, 350., moved, 900.);
        Divider::Zone(Zone::LeftBottom).apply(&mut layout, 0.5, moved, 900.);
        assert_eq!((layout.left_width, layout.right_width, layout.bottom_share), (380., 320., 0.4));
    }
}
