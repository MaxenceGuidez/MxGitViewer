use super::theme::*;
use super::widgets::empty_state;
use anyhow::Result;
use gpui::{
    App, Bounds, Corners, Div, IntoElement, ParentElement as _, Pixels, Point, RenderImage, Size, Styled as _, SvgRenderer, SvgSize,
    Window, canvas, div, fill, outline, point, px, rgb, size,
};
use image::{Frame, RgbaImage};
use mx_git_viewer::git::contents::Version;
use mx_git_viewer::images::{self, Decoded};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Icons up to this side are enlarged, by a whole number.
const ICON_SIDE: u32 = 64;
const ENLARGED_SIDE: u32 = 256;
/// Side a vector picture is drawn with.
const VECTOR_SIDE: f32 = 2048.;
/// Side it is shown with at most.
const VECTOR_SHOWN_SIDE: f32 = 512.;
/// Wider than any page, on any screen.
const INLINE_WIDTH: u32 = 1600;
const CHECKER_SIDE: Pixels = px(8.);
const CHECKER_DARK: u32 = 0x2b2d31;
const CHECKER_LIGHT: u32 = 0x3a3d42;

/// Picture ready to be drawn.
pub struct Picture {
    version: Version,
    /// Largest first, each half the size of the one before. Animations only have one.
    levels: Vec<Arc<RenderImage>>,
    /// Real size, in pixels.
    width: u32,
    height: u32,
    /// Size on screen when there is room for it, in pixels of the screen.
    shown: Size<f32>,
    weight: usize,
    is_transparent: bool,
}

/// One version of a picture, or why it cannot be seen.
pub type Side = Option<Result<Arc<Picture>, String>>;

pub struct Pictures {
    /// Before and after a change. A file alone only has the latter.
    pub sides: [Side; 2],
    is_change: bool,
    started: Instant,
}

impl Pictures {
    /// Pictures of `known` are taken back when their version did not change.
    pub fn read(
        workdir: &Path,
        path: &str,
        versions: [Option<Version>; 2],
        is_change: bool,
        known: &[Arc<Picture>],
        svg: &SvgRenderer,
    ) -> Self {
        let sides: [Side; 2] = versions.map(|version| {
            let version: Version = version?;
            if let Some(picture) = known.iter().find(|picture| picture.version == version) {
                return Some(Ok(picture.clone()));
            }
            Some(Picture::read(workdir, path, version, svg).map(Arc::new).map_err(|error| format!("{error:#}")))
        });
        Self { sides, is_change, started: Instant::now() }
    }

    pub fn all(&self) -> impl Iterator<Item = &Arc<Picture>> {
        self.sides.iter().flatten().filter_map(|side| side.as_ref().ok())
    }

    pub fn render(&self) -> Div {
        let row: Div = div().flex().size_full();
        if !self.is_change { return row.child(self.render_side(1, None)); }
        row.child(self.render_side(0, Some("Before")).border_r_1().border_color(rgb(BORDER)))
            .child(self.render_side(1, Some("After")))
    }

    fn render_side(&self, index: usize, title: Option<&'static str>) -> Div {
        let side: Div = div().flex().flex_col().flex_1().min_w_0().h_full().font_family(UI_FONT);
        let (view, details): (gpui::AnyElement, Option<String>) = match &self.sides[index] {
            Some(Ok(picture)) => {
                (render_picture(picture.clone(), self.started).into_any_element(), Some(picture.description()))
            }
            Some(Err(error)) => (empty_state(error.clone()).into_any_element(), None),
            None => (empty_state(if index == 0 { "New image" } else { "Deleted image" }).into_any_element(), None),
        };
        side.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(TOOLBAR_HEIGHT)
                .gap(px(10.))
                .children(title.map(|title| div().font_weight(gpui::FontWeight::SEMIBOLD).child(title)))
                .children(details.map(|details| div().truncate().text_color(rgb(TEXT_DIM)).child(details))),
        )
        .child(div().flex_1().min_h_0().px(px(20.)).pb(px(20.)).child(view))
    }
}

/// Gives back the room that pictures take on the graphics card, except for the ones still in use.
pub fn release(old: &Pictures, current: Option<&Pictures>, cx: &mut App) {
    let is_used =
        |picture: &Arc<Picture>| current.iter().flat_map(|current| current.all()).any(|other| Arc::ptr_eq(other, picture));
    let unused: Vec<Arc<RenderImage>> =
        old.all().filter(|picture| !is_used(picture)).flat_map(|picture| picture.levels.iter().cloned()).collect();
    for image in unused {
        cx.drop_image(image, None);
    }
}

/// Picture in the middle of a text, at its own size.
pub fn read_inline(path: &str, content: &[u8], svg: &SvgRenderer) -> Result<Arc<RenderImage>> {
    if images::is_vector(path) { return Ok(svg.render_parsed(&svg.parse_svg(content)?, 1.)?); }
    let mut frames: Vec<Frame> = images::decode(path, content)?.frames;
    swap_red_and_blue(&mut frames);
    if frames.len() > 1 { return Ok(drawable(frames)); }
    let frame: Frame = frames.pop().ok_or_else(|| anyhow::anyhow!("This image is empty"))?;
    let mut levels: Vec<RgbaImage> = images::levels(frame.into_buffer());
    let level: usize = levels.iter().rposition(|level| level.width() >= INLINE_WIDTH).unwrap_or(0);
    Ok(drawable(vec![Frame::new(levels.swap_remove(level))]))
}

/// Order of the graphics card.
fn swap_red_and_blue(frames: &mut [Frame]) {
    for frame in frames {
        for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
}

impl Picture {
    fn read(workdir: &Path, path: &str, version: Version, svg: &SvgRenderer) -> Result<Self> {
        let content: Vec<u8> = version.read(workdir)?;
        let weight: usize = content.len();
        if images::is_vector(path) {
            let parsed = svg.parse_svg(&content)?;
            // the renderer doubles the scale it is given
            let natural = svg.render_parsed(&parsed, 0.5)?.size(0).map(|side| i32::from(side).max(1) as f32);
            let scale: f32 = VECTOR_SIDE / natural.width.max(natural.height);
            let drawn: Arc<RenderImage> =
                svg.render_parsed(&parsed, SvgSize::Size(natural.map(|side| gpui::DevicePixels((side * scale).ceil() as i32))))?;
            let side: Size<u32> = drawn.size(0).map(|side| i32::from(side) as u32);
            let bytes: Vec<u8> = drawn.as_bytes(0).unwrap_or_default().to_vec();
            let image: RgbaImage = RgbaImage::from_raw(side.width, side.height, bytes)
                .ok_or_else(|| anyhow::anyhow!("This image cannot be drawn"))?;
            let shown_scale: f32 = VECTOR_SHOWN_SIDE / natural.width.max(natural.height);
            return Ok(Self {
                version,
                width: natural.width as u32,
                height: natural.height as u32,
                shown: natural.map(|side| side * shown_scale.max(1.)),
                weight,
                is_transparent: images::is_transparent(&image),
                levels: images::levels(image).into_iter().map(|level| drawable(vec![Frame::new(level)])).collect(),
            });
        }
        let Decoded { mut frames, width, height } = images::decode(path, &content)?;
        swap_red_and_blue(&mut frames);
        let is_transparent: bool = frames.iter().any(|frame| images::is_transparent(frame.buffer()));
        let side: u32 = width.max(height);
        let times: u32 = if side <= ICON_SIDE { ENLARGED_SIDE / side.max(1) } else { 1 };
        let levels: Vec<Arc<RenderImage>> = match frames.pop() {
            Some(frame) if frames.is_empty() && times > 1 => {
                vec![drawable(vec![Frame::new(images::enlarged(frame.buffer(), times))])]
            }
            Some(frame) if frames.is_empty() => {
                images::levels(frame.into_buffer()).into_iter().map(|level| drawable(vec![Frame::new(level)])).collect()
            }
            last => {
                frames.extend(last);
                vec![drawable(frames)]
            }
        };
        let shown: Size<f32> = size((width * times) as f32, (height * times) as f32);
        Ok(Self { version, levels, width, height, shown, weight, is_transparent })
    }

    fn description(&self) -> String {
        let weight: String = match self.weight {
            weight if weight < 1_000 => format!("{weight} B"),
            weight if weight < 1_000_000 => format!("{:.1} KB", weight as f64 / 1e3),
            weight => format!("{:.1} MB", weight as f64 / 1e6),
        };
        format!("{} × {}, {weight}", self.width, self.height)
    }

    /// Smallest copy that still has a pixel for each one of the screen.
    fn level_for(&self, width: f32) -> &Arc<RenderImage> {
        let is_enough = |level: &&Arc<RenderImage>| i32::from(level.size(0).width) as f32 >= width.floor();
        self.levels.iter().rev().find(is_enough).unwrap_or(&self.levels[0])
    }
}

fn drawable(frames: Vec<Frame>) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(frames))
}

/// Frame on screen after some time, for an animation that starts over at its end.
fn frame_at(image: &RenderImage, elapsed: Duration) -> usize {
    let delays: Vec<Duration> = (0..image.frame_count())
        // no frame lasts no time, whatever the file tells
        .map(|frame| Duration::from(image.delay(frame)).max(Duration::from_millis(20)))
        .collect();
    let length: u128 = delays.iter().map(Duration::as_millis).sum();
    let mut left: u128 = elapsed.as_millis() % length.max(1);
    for (frame, delay) in delays.iter().enumerate() {
        if left < delay.as_millis() { return frame; }
        left -= delay.as_millis();
    }
    0
}

/// Rectangle of a picture in the middle of an area, smaller than its real size when it does not fit.
fn fitted(shown: Size<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let scale: f32 = (area.size.width / shown.width).min(area.size.height / shown.height).min(1.);
    let shown: Size<Pixels> = shown.map(|side| side * scale);
    let offset: Point<Pixels> =
        point((area.size.width - shown.width) / 2., (area.size.height - shown.height) / 2.).map(|side| side.round());
    Bounds::new(area.origin + offset, shown)
}

fn render_picture(picture: Arc<Picture>, started: Instant) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |area, (), window: &mut Window, _| {
            let scale: f32 = window.scale_factor();
            let place: Bounds<Pixels> = fitted(picture.shown.map(|side| px((side / scale).max(1.))), area);
            if picture.is_transparent {
                paint_checker(place, window);
            }
            let level: &Arc<RenderImage> = picture.level_for(f32::from(place.size.width) * scale);
            let frame: usize = match level.frame_count() {
                0 | 1 => 0,
                _ => {
                    window.request_animation_frame();
                    frame_at(level, started.elapsed())
                }
            };
            let _ = window.paint_image(place, place, Corners::default(), level.clone(), frame, false);
            // tells a dark picture from the background
            window.paint_quad(outline(place.dilate(px(1.)), rgb(BORDER), gpui::BorderStyle::Solid));
        },
    )
    .size_full()
}

/// Background seen through transparent pictures.
fn paint_checker(place: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(fill(place, rgb(CHECKER_DARK)));
    let (columns, rows): (usize, usize) =
        ((place.size.width / CHECKER_SIDE).ceil() as usize, (place.size.height / CHECKER_SIDE).ceil() as usize);
    for row in 0..rows {
        for column in (row % 2..columns).step_by(2) {
            let origin: Point<Pixels> =
                place.origin + point(CHECKER_SIDE * column as f32, CHECKER_SIDE * row as f32);
            let square: Bounds<Pixels> = Bounds::new(origin, size(CHECKER_SIDE, CHECKER_SIDE)).intersect(&place);
            window.paint_quad(fill(square, rgb(CHECKER_LIGHT)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Delay;

    #[test]
    fn pictures_shrink_to_fit_and_never_grow() {
        let area: Bounds<Pixels> = Bounds::new(point(px(10.), px(0.)), size(px(200.), px(100.)));
        let fit = |width: f32, height: f32| fitted(size(px(width), px(height)), area);
        assert_eq!(fit(50., 40.), Bounds::new(point(px(85.), px(30.)), size(px(50.), px(40.))));
        assert_eq!(fit(400., 400.), Bounds::new(point(px(60.), px(0.)), size(px(100.), px(100.))));
    }

    #[test]
    fn animations_start_over() {
        let frame = |delay: u32| Frame::from_parts(RgbaImage::new(1, 1), 0, 0, Delay::from_numer_denom_ms(delay, 1));
        let image: RenderImage = RenderImage::new(vec![frame(100), frame(0), frame(50)]);
        let frames: Vec<usize> =
            [0, 99, 100, 119, 120, 169, 170].map(|time| frame_at(&image, Duration::from_millis(time))).into();
        assert_eq!(frames, [0, 0, 1, 1, 2, 2, 0]);
    }
}
