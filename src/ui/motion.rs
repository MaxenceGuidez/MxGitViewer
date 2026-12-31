//! Everything that moves. Loops belong to what takes time, slides to what comes and goes, and cues to what was just done.

use super::theme::{ACCENT, CONTROL_HEIGHT, DISABLED, LINK, ON_ACCENT, TEXT_DIM, TURN, rgb};
use super::widgets::{chevron, icon};
use gpui::{
    AnyElement, App, Context, Div, Easing, ElementId, EntityId, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Point, RenderOnce, Rgba, Stateful, Styled as _, Svg, Task,
    TimedTransformation, Transformation, Window, canvas, div, percentage, point, prelude::FluentBuilder as _, px,
    size,
};
use mx_git_viewer::git::ObjectId;
use mx_git_viewer::settings::Animations;
use std::cell::{Cell, RefCell};
use std::f32::consts::PI;
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(220);
const UNFOLDING: Duration = Duration::from_millis(180);
/// From the colors of a theme to the ones of another.
const FADE: Duration = Duration::from_millis(400);
const FRAME: Duration = Duration::from_millis(16);
/// Turns of a number, and of what it sends around it when it is new.
const ROLL: Duration = Duration::from_millis(320);
const RIPPLE: Duration = Duration::from_millis(1_100);
/// A click that asked for something is not older.
const ASKED: Duration = Duration::from_secs(1);

/// Close to the start of the clock that every animation shares, which GPUI keeps for itself.
pub static CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now);

/// How a drawing moves while its action runs.
enum Path {
    Around,
    /// It leaves this way while the next one comes from the other side. In parts of the size of the drawing.
    Along(f32, f32),
    /// A point goes from a branch to the other.
    Branching,
}

/// Drawing of an action that takes time.
pub struct Glyph {
    still: Option<&'static str>,
    moving: &'static str,
    path: Path,
}

pub const REFRESH: Glyph = Glyph { still: None, moving: "refresh-cw", path: Path::Around };
pub const FETCH: Glyph = Glyph { still: Some("fetch-cloud"), moving: "fetch-arrow", path: Path::Along(0., 0.4) };
pub const PULL: Glyph = Glyph { still: None, moving: "arrow-down-left", path: Path::Along(-0.5, 0.5) };
pub const PUSH: Glyph = Glyph { still: None, moving: "arrow-up-right", path: Path::Along(0.5, -0.5) };
pub const STASH: Glyph = Glyph { still: Some("archive"), moving: "archive-arrow", path: Path::Along(0., 0.3) };
pub const CHECKOUT: Glyph = Glyph { still: Some("git-branch"), moving: "branch-dot", path: Path::Branching };

impl Glyph {
    fn has_moving_part(&self) -> bool {
        !matches!(self.still, Some("archive" | "git-branch"))
    }
}

/// Moves a drawing while something runs. It always finishes what it started, however short the work is.
#[derive(Default)]
pub struct Motion {
    /// With the time that it takes to be back in place.
    start: Option<(Instant, Duration)>,
    end: Option<Task<()>>,
}

impl Motion {
    /// `own` finds this motion in the view that holds it.
    pub fn follow<V: 'static>(&mut self, is_on: bool, own: impl Fn(&mut V) -> &mut Self + 'static, cx: &mut Context<V>) {
        if is_on {
            self.end = None;
            if self.start.is_none() {
                let now: Instant = Instant::now();
                self.start = Some((now, period_at(now.duration_since(*CLOCK))));
                cx.notify();
            }
            return;
        }
        let Some((start, period)) = self.start.filter(|_| self.end.is_none()) else { return };
        let left: f32 = 1. - start.elapsed().div_duration_f32(period).fract();
        self.end = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(period.mul_f32(left)).await;
            let _ = view.update(cx, |view, cx| {
                *own(view) = Self::default();
                cx.notify();
            });
        }));
    }

    pub fn is_on(&self) -> bool {
        self.start.is_some()
    }

    /// The window moves the drawing by itself: the view is not drawn again meanwhile. It is lighter than what is
    /// greyed out along with it, to tell what is running.
    pub fn draw(&self, glyph: &Glyph, size: Pixels, color: impl Into<Hsla>) -> Div {
        let color: Hsla = color.into();
        // greyed out like its button, but still easy to see
        let color: Hsla = if self.is_on() && color == rgb(DISABLED).into() { rgb(TEXT_DIM).into() } else { color };
        let moving = || icon(glyph.moving, size, color).absolute().top_0().left_0();
        let drawing: Div =
            div().relative().flex_none().size(size).children(glyph.still.map(|name| icon(name, size, color)));
        let Some((_, period)) = self.start else {
            // what only shows while it runs is not a part of the icon
            return drawing.when(glyph.has_moving_part(), |drawing| drawing.child(moving()));
        };
        let timed: TimedTransformation = TimedTransformation::new(period);
        match glyph.path {
            Path::Around => drawing.child(
                moving().with_timed_transformation(TimedTransformation::rotation(period, Transformation::default())),
            ),
            Path::Along(x, y) => {
                let away = |side: f32| {
                    Transformation::translate(point(size * x * side, size * y * side)).with_alpha(0.)
                };
                let timed: TimedTransformation = timed.with_translation_easing(Easing::EaseInOut);
                drawing
                    // stays in sight until the next one takes over
                    .child(moving().with_timed_transformation(timed.with_alpha_easing(Easing::Quadratic).to(away(1.))))
                    .child(moving().with_timed_transformation(timed.from(away(-1.))))
            }
            Path::Branching => {
                let quarter: Transformation = Transformation::rotate(percentage(0.25));
                let timed: TimedTransformation = timed.with_easing(Easing::EaseInOut).to(quarter);
                // turns around the center of the curve of the branch
                let point: Svg = icon(glyph.moving, size, rgb(LINK)).absolute().top(size / 8.).left(size / 8.);
                drawing.child(point.with_timed_transformation(timed))
            }
        }
    }
}

/// Close to `TURN`, but such that the shared clock is at the start of a period now: the drawing leaves from its place.
fn period_at(elapsed: Duration) -> Duration {
    let turns: f32 = elapsed.div_duration_f32(TURN).round();
    if turns < 1. { TURN } else { elapsed / turns as u32 }
}

/// Calls `step` from 0 to 1 while everything on screen changes at once, or only with 1 when nothing moves. It stops with
/// its task.
pub fn fade(cx: &mut App, step: impl Fn(f32, &mut App) + 'static) -> Task<()> {
    if cx.reduce_motion() {
        step(1., cx);
        return Task::ready(());
    }
    let start: Instant = Instant::now();
    cx.spawn(async move |cx| {
        loop {
            let part: f32 = start.elapsed().div_duration_f32(FADE).min(1.);
            // slow at both ends
            cx.update(|cx| step(part * part * (3. - 2. * part), cx));
            if part >= 1. { return; }
            cx.background_executor().timer(FRAME).await;
        }
    })
}

/// Slides what is shown and hidden. It turns back from where it is when it is asked to on its way.
pub struct Slide {
    is_shown: Cell<bool>,
    /// Part that was on screen when it left, and when that was.
    start: Cell<Option<(f32, Instant)>>,
}

impl Default for Slide {
    /// Out of sight.
    fn default() -> Self {
        Self::new(false)
    }
}

impl Slide {
    /// Starts in place.
    pub fn new(is_shown: bool) -> Self {
        Self { is_shown: Cell::new(is_shown), start: Cell::new(None) }
    }

    /// Puts it in place at once, for what nobody sees.
    pub fn snap(&self, is_shown: bool) {
        self.is_shown.set(is_shown);
        self.start.set(None);
    }

    /// Part on screen, from 0 to 1. The view is drawn again until it is in place.
    pub fn toward(&self, is_shown: bool, window: &Window, cx: &App) -> f32 {
        let part: f32 = self.aim(is_shown, cx);
        if part != self.target() {
            window.request_animation_frame();
        }
        part
    }

    /// Same as `toward`, for a view that something else draws again.
    pub fn aim(&self, is_shown: bool, cx: &App) -> f32 {
        if is_shown != self.is_shown.get() {
            let part: f32 = self.part();
            self.is_shown.set(is_shown);
            self.start.set((!cx.reduce_motion()).then(|| (part, Instant::now())));
        }
        let part: f32 = self.part();
        if part == self.target() {
            self.start.set(None);
        }
        part
    }

    fn target(&self) -> f32 {
        if self.is_shown.get() { 1. } else { 0. }
    }

    fn part(&self) -> f32 {
        let Some((from, start)) = self.start.get() else { return self.target() };
        self.target() + (from - self.target()) * (1. - eased(start, SLIDE))
    }
}

/// Fast at first, then slower until it is in place.
fn eased(start: Instant, duration: Duration) -> f32 {
    1. - (1. - start.elapsed().div_duration_f32(duration).min(1.)).powi(3)
}

/// Slides a mark from a choice to another.
#[derive(Default)]
pub struct Glide {
    /// Where it leaves from, and when, then where it goes.
    way: Cell<Option<(f32, Instant, f32)>>,
}

impl Glide {
    /// Place of the mark. The view is drawn again until it is there.
    pub fn toward(&self, target: f32, window: &Window, cx: &App) -> f32 {
        let now: Instant = Instant::now();
        let place = |(from, start, to): (f32, Instant, f32)| from + (to - from) * eased(start, SLIDE);
        match self.way.get() {
            Some(way) if way.2 == target => {}
            Some(way) if !cx.reduce_motion() => self.way.set(Some((place(way), now, target))),
            _ => self.way.set(Some((target, now, target))),
        }
        let place: f32 = self.way.get().map_or(target, place);
        if place != target {
            window.request_animation_frame();
        }
        place
    }
}

/// What a button answers with, once.
#[derive(Clone, Copy, PartialEq)]
pub enum Cue {
    Pressed,
    /// It cannot be used now, or Git refused what it asked for.
    Refused,
    /// What it asked for is done.
    Done,
}

impl Cue {
    fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Pressed => 300,
            Self::Refused => 340,
            Self::Done => 1_200,
        })
    }
}

struct Played {
    id: ElementId,
    cue: Cue,
    start: Instant,
    view: EntityId,
}

/// The button that was pressed to ask for something, to give it the answer later.
pub struct Asker {
    id: ElementId,
    view: EntityId,
}

thread_local! {
    static CUES: RefCell<Vec<Played>> = const { RefCell::new(Vec::new()) };
}

/// Moves what has this identifier in a view.
pub fn play(id: impl Into<ElementId>, cue: Cue, view: EntityId, cx: &mut App) {
    if cx.reduce_motion() { return; }
    let id: ElementId = id.into();
    CUES.with_borrow_mut(|cues| {
        cues.retain(|played| played.id != id && played.start.elapsed() < Cue::Done.duration());
        cues.push(Played { id, cue, start: Instant::now(), view });
    });
    cx.notify(view);
}

/// The cue that something plays, with how far it is from 0 to 1. The view is drawn again until its end.
pub fn playing(id: &ElementId, window: &Window) -> Option<(Cue, f32)> {
    let (cue, start): (Cue, Instant) = CUES.with_borrow(|cues| {
        cues.iter().rfind(|played| played.id == *id).map(|played| (played.cue, played.start))
    })?;
    let part: f32 = start.elapsed().div_duration_f32(cue.duration());
    if part >= 1. { return None; }
    window.request_animation_frame();
    Some((cue, part))
}

impl Asker {
    /// The button that was pressed just now.
    pub fn last() -> Option<Self> {
        CUES.with_borrow(|cues| {
            let played: &Played = cues.last().filter(|played| played.cue == Cue::Pressed && played.start.elapsed() < ASKED)?;
            Some(Self { id: played.id.clone(), view: played.view })
        })
    }

    pub fn answer(self, cue: Cue, cx: &mut App) {
        play(self.id, cue, self.view, cx);
    }
}

/// Plays how a button is pressed. It has to be the child of that button, which it covers.
pub fn pressing(id: ElementId, is_enabled: bool, window: &Window) -> Div {
    let view: EntityId = window.current_view();
    let cue: Cue = if is_enabled { Cue::Pressed } else { Cue::Refused };
    div().absolute().inset_0().on_mouse_down(MouseButton::Left, move |_, _, cx| play(id.clone(), cue, view, cx))
}

/// Where a cue moves a whole button: down when it is pressed, and from side to side when it refuses.
pub fn nudge(played: Option<(Cue, f32)>) -> Point<Pixels> {
    match played {
        Some((Cue::Pressed, part)) => point(px(0.), px(1.5 * (PI * part).sin())),
        Some((Cue::Refused, part)) => point(shake(part), px(0.)),
        _ => Point::default(),
    }
}

fn shake(part: f32) -> Pixels {
    px(4. * (4. * PI * part).sin() * (1. - part))
}

/// Icon of a button, with the gesture that its drawing suggests.
#[derive(IntoElement)]
pub struct LiveIcon {
    pub id: ElementId,
    pub name: String,
    pub size: Pixels,
    pub color: Rgba,
    pub is_enabled: bool,
}

impl LiveIcon {
    /// Every part of the drawing, with its place on the way.
    fn parts(&self, cue: Cue, part: f32) -> Vec<(&str, Transformation)> {
        let name: &str = &self.name;
        let unit: Pixels = self.size / 24.;
        // there and back
        let swing: f32 = (PI * part).sin();
        let along = |x: f32, y: f32| Transformation::translate(point(unit * x, unit * y));
        let scale = |factor: f32| Transformation::scale(size(factor, factor));
        let turn = |degrees: f32| Transformation::rotate(percentage((degrees / 360.).rem_euclid(1.)));
        match (cue, name) {
            (Cue::Refused, _) => vec![(name, Transformation::translate(point(shake(part), px(0.))))],
            (Cue::Done, _) if part < 0.78 => {
                let entrance: f32 = (part / 0.14).min(1.);
                vec![("check", scale(0.4 + 0.6 * entrance + 0.25 * (PI * (part / 0.22).min(1.)).sin()).with_alpha(entrance))]
            }
            (Cue::Done, _) => {
                let back: f32 = (part - 0.78) / 0.22;
                vec![(name, scale(0.6 + 0.4 * back).with_alpha(back))]
            }
            // its six teeth are the same: it can stop on any of them
            (_, "settings") => vec![(name, turn(60. * (1. - (1. - part).powi(3))))],
            (_, "circle-question-mark") => vec![(name, turn(-24. * (2. * PI * part).sin() * (1. - part * 0.4)))],
            (_, "undo-2") => vec![(name, turn(-26. * swing).with_translation(point(unit * -4. * swing, px(0.))))],
            (_, "eye") => vec![(name, Transformation::scale(size(1., 1. - 0.92 * swing)))],
            (_, "chevrons-up-down") => vec![("half-up", along(0., -4. * swing)), ("half-down", along(0., 4. * swing))],
            (_, "chevrons-down-up") => {
                // the same halves, on the other side of each other
                vec![("half-up", along(0., 11. - 3. * swing)), ("half-down", along(0., 3. * swing - 11.))]
            }
            (_, "archive") => vec![
                ("archive-box", Transformation::default()),
                ("archive-lid", turn(-8. * swing).with_translation(point(px(0.), unit * -4. * swing))),
            ],
            _ => vec![(name, scale(1. - 0.16 * (PI * (part / 0.7).min(1.)).sin()))],
        }
    }
}

impl RenderOnce for LiveIcon {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let parts: Vec<(&str, Transformation)> = match playing(&self.id, window) {
            Some((cue, part)) => self.parts(cue, part),
            None => vec![(&self.name, Transformation::default())],
        };
        let drawing: Div = div().relative().flex_none().size(self.size).children(parts.into_iter().map(|(name, moved)| {
            icon(name, self.size, self.color).absolute().top_0().left_0().with_transformation(moved)
        }));
        pressing(self.id, self.is_enabled, window).flex().items_center().justify_center().child(drawing)
    }
}

/// Icon that flies away once its work is done, while the next one comes.
pub fn flight(glyph: &Glyph, size: Pixels, color: Rgba, part: f32) -> Div {
    let Path::Along(x, y) = glyph.path else { return div() };
    let (place, alpha): (f32, f32) = match part {
        part if part < 0.2 => (-0.3 * (part / 0.2), 1.),
        part if part < 0.5 => {
            let away: f32 = (part - 0.2) / 0.3;
            (-0.3 + 2.8 * away * away, 1. - away)
        }
        part => {
            let left: f32 = (1. - (part - 0.5) / 0.5).powi(3);
            (-1.4 * left, 1. - left)
        }
    };
    let moved: Transformation = Transformation::translate(point(size * x * place, size * y * place)).with_alpha(alpha);
    div().flex_none().size(size).child(icon(glyph.moving, size, color).with_transformation(moved))
}

/// Beats twice when it comes, to be seen, then stays still.
pub fn beating(id: &'static str, drawing: Svg) -> AnyElement {
    let beat: gpui::Animation = gpui::Animation::new(Duration::from_millis(900));
    gpui::AnimationExt::with_animation(drawing, id, beat, |drawing, part| {
        let factor: f32 = 1. + 0.28 * (2. * PI * part).sin().abs();
        drawing.with_transformation(Transformation::scale(size(factor, factor)))
    })
    .into_any_element()
}

/// Number beside the name of a button. It rolls when it changes, and leaves once there is nothing to count.
#[derive(IntoElement)]
pub struct Counter {
    pub key: ElementId,
    pub count: u32,
    /// More of it is news that the user did not make.
    pub is_news: bool,
}

struct Counted {
    now: u32,
    before: u32,
    since: Option<Instant>,
}

impl RenderOnce for Counter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count: u32 = self.count;
        let is_reduced: bool = cx.reduce_motion();
        let counted = window.use_keyed_state(self.key, cx, |_, _| Counted { now: count, before: count, since: None });
        let (before, since): (u32, Option<Instant>) = counted.update(cx, |counted, _| {
            if counted.now != count {
                counted.before = std::mem::replace(&mut counted.now, count);
                counted.since = (!is_reduced).then(Instant::now);
            }
            counted.since = counted.since.filter(|since| since.elapsed() < RIPPLE);
            (counted.before, counted.since)
        });
        let part: f32 = since.map_or(1., |since| eased(since, ROLL));
        let presence: f32 = match (before, count) {
            _ if since.is_none() => f32::from(count > 0),
            (0, _) => part,
            (_, 0) => 1. - part,
            _ => 1.,
        };
        if since.is_some() {
            window.request_animation_frame();
        }
        // out of the row, which would leave a space for it otherwise
        if presence == 0. { return div().absolute(); }
        const HEIGHT: Pixels = px(16.);
        let rises: f32 = if count > before { 1. } else { -1. };
        let is_rolling: bool = part < 1. && before > 0 && count > 0;
        let number = |number: u32, place: f32| {
            div().h(HEIGHT).flex().items_center().relative().top(HEIGHT * place).child(number.to_string())
        };
        let ripple: Option<Div> = since.filter(|_| self.is_news && count > before).map(|since| {
            let part: f32 = eased(since, RIPPLE);
            let reach: Pixels = px(-9. * part);
            div()
                .absolute()
                .top(reach)
                .bottom(reach)
                .left(reach)
                .right(reach)
                .rounded_full()
                .border_2()
                .border_color(rgb(ACCENT))
                .opacity(1. - part)
        });
        div()
            .relative()
            .flex_none()
            // its room and the space before it go away with it, on the side where there is no name
            .ml(px(5.) * (presence - 1.))
            .mr(HEIGHT * (presence - 1.))
            .opacity(presence)
            .children(ripple)
            .child(
                div()
                    .relative()
                    .flex()
                    .justify_center()
                    .overflow_hidden()
                    .h(HEIGHT)
                    .min_w(HEIGHT)
                    .px(px(5.))
                    .rounded_full()
                    .bg(rgb(ACCENT))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(ON_ACCENT))
                    .child(number(if count > 0 { count } else { before }, if is_rolling { rises * (1. - part) } else { 0. }))
                    .when(is_rolling, |pill| {
                        pill.child(
                            div().absolute().inset_0().flex().justify_center().child(number(before, -rises * part)),
                        )
                    }),
            )
    }
}

/// Rows of a list that come from under the one that was clicked, or go back there. Only the ones on screen move.
#[derive(Clone, Copy, Default)]
pub struct Unfold {
    /// Row that was clicked, whether it opens, and since when.
    turned: Option<(usize, bool, Instant)>,
    /// Rows that came or went after it.
    moved: Option<(usize, Instant)>,
}

impl Unfold {
    /// Turns the arrow of a row.
    pub fn turn(&mut self, row: usize, is_open: bool, cx: &App) {
        self.turned = (!cx.reduce_motion()).then(|| (row, is_open, Instant::now()));
        self.moved = None;
    }

    /// Moves the rows after it, once the list has them.
    pub fn follow(&mut self, before: usize, after: usize) {
        if before != after && self.turned.is_some() {
            self.moved = Some((before.abs_diff(after), Instant::now()));
        }
    }

    pub fn chevron(&self, row: usize, is_open: bool) -> Svg {
        let Some((_, _, start)) = self.turned.filter(|turned| (turned.0, turned.1) == (row, is_open)) else {
            return chevron(is_open);
        };
        let part: f32 = eased(start, UNFOLDING);
        if part == 1. { return chevron(is_open); }
        let turned: f32 = if is_open { part } else { 1. - part };
        chevron(false).with_transformation(Transformation::rotate(percentage(turned / 4.)))
    }

    /// Draws the rows of a list, with `draw` for the ones of a range.
    pub fn draw(
        &self,
        range: Range<usize>,
        count: usize,
        height: Pixels,
        window: &Window,
        mut draw: impl FnMut(Range<usize>) -> Vec<AnyElement>,
    ) -> Vec<AnyElement> {
        let Some((row, is_open, start)) = self.turned else { return draw(range) };
        let part: f32 = eased(self.moved.map_or(start, |(_, start)| start), UNFOLDING);
        if part == 1. { return draw(range); }
        window.request_animation_frame();
        let Some((moved, _)) = self.moved else { return draw(range) };
        let first: usize = row + 1;
        // what is out of sight does not have to travel
        let shown: f32 = moved.min(range.end.saturating_sub(first)) as f32;
        if !is_open {
            return draw(range.clone())
                .into_iter()
                .zip(range)
                .map(|(element, index)| match index >= first {
                    true => div().relative().w_full().h(height).top(height * (shown * (1. - part))).child(element).into_any_element(),
                    false => element,
                })
                .collect();
        }
        // the rows after the new ones start from where they were, which is higher than their place
        let late: f32 = moved as f32 - shown * part;
        let after: usize = first + moved;
        let place = || div().relative().w_full().h(height);
        let last: usize = range.end.saturating_sub(1);
        // some of them are not in the list yet: the last row brings them
        let extra: Range<usize> = range.end.max(after)..((range.end as f32 + late).ceil() as usize).min(count);
        let mut late_ones: Vec<AnyElement> = if extra.is_empty() { Vec::new() } else { draw(extra.clone()) };
        draw(range.clone())
            .into_iter()
            .zip(range)
            .map(|(element, index)| {
                let element: AnyElement = match index {
                    index if index < first => element,
                    index if index >= after => place().top(-height * late).child(element).into_any_element(),
                    index => {
                        let part: f32 = (shown * part - (index - first) as f32).clamp(0., 1.);
                        place().child(div().h(height * part).overflow_hidden().child(element)).into_any_element()
                    }
                };
                if index != last || extra.is_empty() { return element; }
                let brought = std::mem::take(&mut late_ones).into_iter().zip(extra.clone()).map(|(element, index)| {
                    let top: Pixels = height * ((index - last) as f32 - late);
                    div().absolute().left_0().right_0().top(top).h(height).child(element)
                });
                place().child(element).children(brought).into_any_element()
            })
            .collect()
    }
}

/// Lights a commit that the user just made, once the history shows it.
#[derive(Default)]
pub struct Arrival {
    /// Last commit of the branch, and since when it is on screen.
    head: Option<(ObjectId, Instant)>,
    expected: Option<Instant>,
    lit: Option<(ObjectId, Instant)>,
}

impl Arrival {
    /// The history can show a commit before Git is done with it, or some time after.
    const WAIT: Duration = Duration::from_secs(4);
    const LIGHT: Duration = Duration::from_millis(1_200);

    pub fn expect(&mut self) {
        match self.head {
            Some((id, since)) if since.elapsed() < Duration::from_secs(1) => self.lit = Some((id, Instant::now())),
            _ => self.expected = Some(Instant::now()),
        }
    }

    pub fn follow(&mut self, head: Option<ObjectId>) {
        let Some(head) = head.filter(|head| self.head.is_none_or(|(known, _)| known != *head)) else { return };
        let now: Instant = Instant::now();
        self.head = Some((head, now));
        if self.expected.take().is_some_and(|since| since.elapsed() < Self::WAIT) {
            self.lit = Some((head, now));
        }
    }

    /// The commit, and how much light is left on it.
    pub fn lit(&self, window: &Window, cx: &App) -> Option<(ObjectId, f32)> {
        let (id, start) = self.lit.filter(|_| !cx.reduce_motion())?;
        let left: f32 = 1. - start.elapsed().div_duration_f32(Self::LIGHT);
        if left <= 0. { return None; }
        window.request_animation_frame();
        Some((id, left))
    }
}

/// Size of what comes and goes, known once it was drawn.
#[derive(Clone, Default)]
pub struct Measure(Rc<Cell<Pixels>>);

impl Measure {
    /// Shows a part of a row of things, from its start, and learns how wide it is.
    pub fn widen(&self, part: f32, content: impl IntoElement) -> Div {
        let width: Rc<Cell<Pixels>> = self.0.clone();
        let whole: Div = div().relative().flex().flex_none().h_full().items_center().child(content).child(
            canvas(move |bounds, _, _| width.set(bounds.size.width), |_, (), _, _| ()).absolute().inset_0(),
        );
        div().flex().flex_none().h_full().overflow_hidden().w(self.0.get() * part).opacity(part).child(whole)
    }
}

/// Opens what a menu shows from top to bottom. It starts over each time that it comes.
pub fn unfolding(id: impl Into<ElementId>, content: impl IntoElement, window: &mut Window, cx: &mut App) -> Div {
    let opening = window.use_keyed_state(id, cx, |_, _| (Rc::<Cell<Pixels>>::default(), Cell::new(None::<Instant>)));
    let (height, start): &(Rc<Cell<Pixels>>, Cell<Option<Instant>>) = opening.read(cx);
    // the first frame only measures it, and can take long: the way starts after
    if height.get() > px(0.) && start.get().is_none() {
        start.set(Some(Instant::now()));
    }
    let part: f32 = if cx.reduce_motion() { 1. } else { start.get().map_or(0., |start| eased(start, SLIDE)) };
    if part == 1. { return div().child(content); }
    window.request_animation_frame();
    let measured: Rc<Cell<Pixels>> = height.clone();
    let whole: Div = div().relative().flex_none().child(content).child(
        canvas(move |bounds, _, _| measured.set(bounds.size.height), |_, (), _, _| ()).absolute().inset_0(),
    );
    div().flex().flex_col().overflow_hidden().h(height.get() * part).child(whole)
}

/// Two buttons of a bar that slide behind the one on their left.
pub fn tucked(part: f32, buttons: [Stateful<Div>; 2]) -> Option<Div> {
    if part == 0. { return None; }
    let gap: Pixels = px(4.);
    let width: Pixels = CONTROL_HEIGHT * 2. + gap;
    let row: Div = div().absolute().top_0().right_0().w(width).flex().gap(gap).children(buttons);
    Some(
        div()
            .relative()
            .flex_none()
            .h(CONTROL_HEIGHT)
            .w(width * part)
            // the gap of the bar goes away with them
            .ml(-gap * (1. - part))
            .when(part < 1., |area| area.overflow_hidden().opacity(part))
            .child(row),
    )
}

/// Applies the choice of the user, and the one of Windows.
pub fn apply(animations: Animations, cx: &mut App) {
    cx.set_reduce_motion(animations == Animations::Off || is_reduced());
}

/// Whether Windows is asked to move as little as possible, in its accessibility settings.
#[cfg(windows)]
pub fn is_reduced() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut is_animated: i32 = 1;
    // SAFETY: this parameter writes a BOOL
    let is_read: i32 =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut is_animated).cast(), 0) };
    is_read != 0 && is_animated == 0
}

#[cfg(not(windows))]
pub fn is_reduced() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_motion_leaves_from_its_place() {
        for milliseconds in [0, 100, 400, 700, 1_234, 10_000, 86_400_123] {
            let elapsed: Duration = Duration::from_millis(milliseconds);
            let period: Duration = period_at(elapsed);
            assert!(period >= TURN / 2 && period <= TURN * 3 / 2, "{period:?} after {elapsed:?}");
            if elapsed < TURN / 2 { continue; }
            let turns: f64 = elapsed.as_secs_f64() / period.as_secs_f64();
            assert!((turns - turns.round()).abs() < 1e-3, "{turns} turns after {elapsed:?}");
        }
    }
}
