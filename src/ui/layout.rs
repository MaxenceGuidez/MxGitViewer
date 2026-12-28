use super::theme::*;
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Div, Global, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, Render, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb,
};
use mx_git_viewer::settings::{Layout, Panel};

/// Space between two panels, which is also what moves their border.
pub const GAP: f32 = 6.;
/// Kept free for the history or the viewer when columns are wide.
const MAIN_MIN_WIDTH: f32 = 420.;
const LOG_MIN_WIDTH: f32 = 340.;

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
    /// Width of a column, on one side or the other of the border.
    Column { panel: Panel, is_after: bool },
    Branches,
    Details,
    /// Between the history and the viewer.
    Stack { is_history_first: bool },
}

impl Divider {
    /// Moves the border by a distance, starting from the size it had when the drag began.
    fn apply(self, layout: &mut Layout, start: f32, distance: Point<f32>, height: f32) {
        match self {
            Self::Column { panel, is_after } => {
                let width: f32 = (start + if is_after { -distance.x } else { distance.x }).clamp(200., 900.);
                match panel {
                    Panel::Files => layout.files_width = width,
                    _ => layout.changes_width = width,
                }
            }
            Self::Branches => layout.branches_width = (start + distance.x).clamp(130., 500.),
            Self::Details => layout.details_width = (start - distance.x).clamp(180., 700.),
            Self::Stack { is_history_first } => {
                let share: f32 = distance.y / height.max(1.);
                layout.history_share = (start + if is_history_first { share } else { -share }).clamp(0.15, 0.85);
            }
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
        Divider::Stack { .. } => handle.h(px(GAP)).w_full().cursor_row_resize(),
        _ => handle.w(px(GAP)).h_full().cursor_col_resize(),
    }
}

/// Widths of the open columns, reduced together when the window is too narrow for them.
pub fn column_widths(layout: &Layout, available: f32) -> impl Fn(Panel) -> f32 + use<> {
    let (files, changes): (f32, f32) = (layout.files_width, layout.changes_width);
    let wanted = move |panel: Panel| if panel == Panel::Files { files } else { changes };
    let total: f32 = layout.open.iter().filter(|panel| panel.is_column()).map(|&panel| wanted(panel)).sum();
    let factor: f32 = ((available - MAIN_MIN_WIDTH).max(0.) / total.max(1.)).min(1.);
    move |panel| (wanted(panel) * factor).round()
}

/// Widths of the branches and of the commit details in a history that wide.
pub fn history_widths(layout: &Layout, available: f32) -> (f32, f32) {
    let branches: f32 = if layout.has_branches { layout.branches_width } else { 0. };
    let factor: f32 = ((available - LOG_MIN_WIDTH).max(0.) / (branches + layout.details_width)).min(1.);
    ((branches * factor).round(), (layout.details_width * factor).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_shrink_to_leave_room_for_the_history() {
        let layout: Layout = Layout { open: Panel::ALL.to_vec(), ..Layout::default() };
        let wide = column_widths(&layout, 1500.);
        assert_eq!((wide(Panel::Files), wide(Panel::Changes)), (280., 350.));
        let narrow = column_widths(&layout, 735.);
        assert_eq!((narrow(Panel::Files), narrow(Panel::Changes)), (140., 175.));
        assert_eq!(history_widths(&layout, 1000.), (210., 290.));
        assert_eq!(history_widths(&layout, 590.), (105., 145.));
    }

    #[test]
    fn borders_follow_the_mouse_on_both_sides() {
        let mut layout: Layout = Layout::default();
        let right: Point<f32> = Point { x: 30., y: 90. };
        Divider::Column { panel: Panel::Files, is_after: false }.apply(&mut layout, 280., right, 900.);
        Divider::Column { panel: Panel::Changes, is_after: true }.apply(&mut layout, 350., right, 900.);
        Divider::Stack { is_history_first: true }.apply(&mut layout, 0.5, right, 900.);
        assert_eq!((layout.files_width, layout.changes_width, layout.history_share), (310., 320., 0.6));
    }
}
