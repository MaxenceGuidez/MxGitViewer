use super::layout::is_simple;
use super::motion;
use std::rc::Rc;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};
use std::time::Duration;
use gpui::{App, Context, Global, Hsla, Pixels, Rgba, SharedString, Task, hsla, px};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeConfig, ThemeRegistry, ThemeMode};
use mx_git_viewer::git::refs::RefKind;
use mx_git_viewer::git::status::ChangeKind;
use mx_git_viewer::settings;

mod agate;
mod citrine;
mod cobalt;
mod fluorite;
mod graphite;
mod jade;
mod kunzite;
mod lapis;
mod larimar;
mod malachite;
mod mica;
mod morganite;
mod olivine;
mod onyx;
mod pyrite;
mod quartz;
mod silex;
mod talc;
mod tanzanite;
mod tourmaline;
mod turquoise;
mod vanadinite;

/// Declares the variables that every color of the interface comes from, and what a theme has to give.
macro_rules! variables {
    (
        colors { $($(#[$about:meta])* $color:ident $solid:ident,)* }
        tints { $($(#[$tint_about:meta])* $tint:ident $clear:ident,)* }
    ) => {
        /// A theme: one color for each variable. A new one is a file like `graphite.rs`, with its name in `settings::Theme`
        /// and its place in `palette_of`.
        #[derive(Clone)]
        pub struct Palette {
            pub is_dark: bool,
            /// Hue of the lane of the main branch in degrees, then saturation and lightness of every lane.
            pub lanes: (f32, f32, f32),
            $(pub $solid: u32,)*
            $(pub $clear: u32,)*
        }

        impl Palette {
            /// Colors on the way to another theme, from 0 to 1.
            fn toward(&self, other: &Self, part: f32) -> Self {
                let lane = |from: f32, to: f32| from + (to - from) * part;
                Self {
                    is_dark: if part < 0.5 { self.is_dark } else { other.is_dark },
                    lanes: (
                        lane(self.lanes.0, other.lanes.0),
                        lane(self.lanes.1, other.lanes.1),
                        lane(self.lanes.2, other.lanes.2),
                    ),
                    $($solid: blend(self.$solid, other.$solid, part),)*
                    $($clear: blend(self.$clear, other.$clear, part),)*
                }
            }
        }

        $($(#[$about])* pub const $color: Color = Color::Variable(|palette| palette.$solid);)*
        $($(#[$tint_about])* pub const $tint: Tint = Tint(|palette| palette.$clear);)*
    };
}

variables! {
    colors {
        /// Behind the panels, and the title bar.
        WINDOW window,
        /// Behind what a panel shows.
        ISLAND island,
        /// Menus, dialogs and tooltips.
        RAISED raised,
        BORDER border,
        CONTROL_BORDER control_border,
        HOVER hover,
        CONTROL_HOVER control_hover,
        CONTROL_ACTIVE control_active,
        /// Tab of the repository on screen, in the title bar.
        TAB_ACTIVE tab_active,
        TAB_HOVER tab_hover,
        /// Cross of a tab under the mouse.
        CLOSE_HOVER close_hover,
        /// Of the scrollbars.
        THUMB thumb,
        THUMB_HOVER thumb_hover,
        TEXT text,
        TEXT_DIM text_dim,
        TEXT_FAINT text_faint,
        LINK link,
        /// Buttons that cannot be used now.
        DISABLED disabled,
        LINE_NUMBER line_number,
        /// Behind the letters that are selected.
        TEXT_SELECTION text_selection,
        ACCENT accent,
        ACCENT_HOVER accent_hover,
        ACCENT_ACTIVE accent_active,
        /// Over the accent, and any other color as strong.
        ON_ACCENT on_accent,
        SELECTION selection,
        SELECTION_INACTIVE selection_inactive,
        DANGER danger,
        DANGER_HOVER danger_hover,
        DANGER_ACTIVE danger_active,
        /// Behind the check of a button whose work is done.
        DONE done,
        CHECK_BORDER check_border,
        GREEN green,
        RED red,
        YELLOW yellow,
        /// Files from outside of the repository.
        ORANGE orange,
        ORANGE_ACTIVE orange_active,
        PURPLE purple,
        /// Files that changed: always a blue, away from the green of the new ones and the red of the conflicts.
        MODIFIED modified,
        /// What only the expert interface does.
        EXPERT expert,
        /// Behind what waits for the user.
        WARNING warning,
        UNTRACKED untracked,
        IGNORED ignored,
        FOLDER folder,
        /// Commits of the current branch.
        IN_HEAD in_head,
        IN_HEAD_HOVER in_head_hover,
        REF_GREEN ref_green,
        TAG_GREY tag_grey,
        /// A tag that a server has too.
        TAG_BLUE tag_blue,
        DIFF_ADDED diff_added,
        DIFF_REMOVED diff_removed,
        DIFF_CHANGED diff_changed,
        DIFF_CHANGED_WORD diff_changed_word,
        DIFF_EMPTY diff_empty,
        CONFLICT conflict,
        CONFLICT_WORD conflict_word,
        /// Lines of a conflict that has its answer.
        RESOLVED resolved,
        /// Behind what a search finds.
        FOUND found,
        FOUND_CURRENT found_current,
        ACTIVE_LINE active_line,
        GUIDE guide,
        /// Guide of the brackets at the cursor.
        GUIDE_ACTIVE guide_active,
        BRACKET bracket,
        /// Behind what stands for a folded block.
        FOLDED folded,
        MARK_ADDED mark_added,
        MARK_MODIFIED mark_modified,
        MARK_DELETED mark_deleted,
        CODE_KEYWORD code_keyword,
        CODE_STRING code_string,
        CODE_NUMBER code_number,
        CODE_COMMENT code_comment,
        CODE_TYPE code_type,
        CODE_FUNCTION code_function,
        /// Squares behind a picture that is transparent.
        CHECKER_DARK checker_dark,
        CHECKER_LIGHT checker_light,
        ICON_GREY icon_grey,
        ICON_LIGHT icon_light,
        ICON_BLUE icon_blue,
        ICON_NAVY icon_navy,
        ICON_SKY icon_sky,
        ICON_TEAL icon_teal,
        ICON_GREEN icon_green,
        ICON_FOREST icon_forest,
        ICON_LIME icon_lime,
        ICON_YELLOW icon_yellow,
        ICON_GOLD icon_gold,
        ICON_ORANGE icon_orange,
        ICON_RUST icon_rust,
        ICON_RED icon_red,
        ICON_CRIMSON icon_crimson,
        ICON_PINK icon_pink,
        ICON_PURPLE icon_purple,
        ICON_VIOLET icon_violet,
    }
    tints {
        RED_TINT red_tint,
        CRASH_TINT crash_tint,
        GREEN_TINT green_tint,
        YELLOW_TINT yellow_tint,
        /// Contents that are the same on both sides.
        BLUE_TINT blue_tint,
        ORANGE_TINT orange_tint,
        ORANGE_HOVER orange_hover,
        EXPERT_TINT expert_tint,
        /// Lines of the latest commit in a blame, over the background. Older ones are fainter.
        BLAME_LATEST blame_latest,
        /// Where a file or a panel would go.
        DROP_TARGET drop_target,
        DROP_AREA drop_area,
        /// Over the colors of a diff.
        SIDE_ACTIVE_LINE side_active_line,
        LINK_HOVER link_hover,
        /// Part of the work that is done, over the button.
        FILLED filled,
    }
}

/// Color of the interface, which depends on the theme.
#[derive(Clone, Copy, Debug)]
pub enum Color {
    Variable(fn(&Palette) -> u32),
    /// The same in every theme, as the one of a logo.
    Fixed(u32),
}

/// Same, with an opacity: it goes over something else.
#[derive(Clone, Copy)]
pub struct Tint(fn(&Palette) -> u32);

/// The colors on screen, which are between two themes while one replaces the other.
static CURRENT: RwLock<Palette> = RwLock::new(graphite::GRAPHITE);

/// Theme that the colors on screen are the ones of, or go to.
struct Shown {
    chosen: &'static Palette,
    _fade: Task<()>,
}

impl Global for Shown {}

/// The one on screen.
fn palette() -> RwLockReadGuard<'static, Palette> {
    CURRENT.read().unwrap_or_else(PoisonError::into_inner)
}

/// Each part of a color goes its own way, its opacity too.
fn blend(from: u32, to: u32, part: f32) -> u32 {
    let (from, to): ([u8; 4], [u8; 4]) = (from.to_be_bytes(), to.to_be_bytes());
    u32::from_be_bytes(std::array::from_fn(|index| {
        let (from, to): (f32, f32) = (f32::from(from[index]), f32::from(to[index]));
        (from + (to - from) * part).round() as u8
    }))
}

impl Color {
    fn of(self, palette: &Palette) -> Rgba {
        gpui::rgb(match self {
            Self::Variable(value) => value(palette),
            Self::Fixed(value) => value,
        })
    }
}

pub fn rgb(color: Color) -> Rgba {
    color.of(&palette())
}

pub fn rgba(tint: Tint) -> Rgba {
    gpui::rgba(tint.0(&palette()))
}

/// Time that the arrows of a refresh take to go around, and every other drawing to be back in place.
pub const TURN: Duration = Duration::from_millis(600);

pub const UI_FONT: &str = "Inter";
pub const MONO_FONT: &str = "JetBrains Mono";
pub const FONT_SIZE: Pixels = px(13.);
pub const SMALL_FONT_SIZE: Pixels = px(12.);
pub const ROW_HEIGHT: Pixels = px(26.);
pub const TREE_ROW_HEIGHT: Pixels = px(24.);
pub const TITLE_BAR_HEIGHT: Pixels = px(40.);
pub const TOOLBAR_HEIGHT: Pixels = px(40.);
/// Of a line of text.
pub const LINE_HEIGHT: Pixels = px(20.);
pub const STATUS_BAR_HEIGHT: Pixels = px(24.);
/// Shared by every button, field and tab, so that they line up.
pub const CONTROL_HEIGHT: Pixels = px(28.);
pub const CONTROL_RADIUS: Pixels = px(6.);
pub const ISLAND_RADIUS: Pixels = px(9.);

pub fn change_color(kind: ChangeKind, cx: &App) -> Rgba {
    rgb(match kind {
        // the simple interface does not tell the files that Git follows from the others
        ChangeKind::Untracked if is_simple(cx) => GREEN,
        ChangeKind::Modified | ChangeKind::Renamed => MODIFIED,
        ChangeKind::Added => GREEN,
        ChangeKind::Deleted => TEXT_FAINT,
        ChangeKind::Conflicted => RED,
        ChangeKind::Untracked => UNTRACKED,
    })
}

/// Color of the label of a ref. `YELLOW` tells where the user is.
pub fn ref_color(kind: RefKind) -> Color {
    match kind {
        RefKind::Local => REF_GREEN,
        RefKind::Remote => PURPLE,
        RefKind::Tag | RefKind::Stash => TAG_GREY,
    }
}

pub fn tag_color(is_sent: bool) -> Color {
    if is_sent { TAG_BLUE } else { TAG_GREY }
}

/// Lane colors: the first one is the main branch, others are spread around it.
pub fn lane_color(index: u16) -> Hsla {
    // from the hue of the first one
    const TURNS: [f32; 10] = [0., 26., 322., 80., 270., 134., 300., 50., 155., 230.];
    let (hue, saturation, lightness): (f32, f32, f32) = palette().lanes;
    hsla(((hue + TURNS[index as usize % TURNS.len()]) / 360.).rem_euclid(1.), saturation, lightness, 1.)
}

fn palette_of(theme: settings::Theme) -> &'static Palette {
    match theme {
        settings::Theme::Graphite => &graphite::GRAPHITE,
        settings::Theme::Onyx => &onyx::ONYX,
        settings::Theme::Silex => &silex::SILEX,
        settings::Theme::Lapis => &lapis::LAPIS,
        settings::Theme::Cobalt => &cobalt::COBALT,
        settings::Theme::Tanzanite => &tanzanite::TANZANITE,
        settings::Theme::Agate => &agate::AGATE,
        settings::Theme::Tourmaline => &tourmaline::TOURMALINE,
        settings::Theme::Vanadinite => &vanadinite::VANADINITE,
        settings::Theme::Pyrite => &pyrite::PYRITE,
        settings::Theme::Olivine => &olivine::OLIVINE,
        settings::Theme::Malachite => &malachite::MALACHITE,
        settings::Theme::Turquoise => &turquoise::TURQUOISE,
        settings::Theme::Fluorite => &fluorite::FLUORITE,
        settings::Theme::Quartz => &quartz::QUARTZ,
        settings::Theme::Talc => &talc::TALC,
        settings::Theme::Citrine => &citrine::CITRINE,
        settings::Theme::Mica => &mica::MICA,
        settings::Theme::Morganite => &morganite::MORGANITE,
        settings::Theme::Kunzite => &kunzite::KUNZITE,
        settings::Theme::Larimar => &larimar::LARIMAR,
        settings::Theme::Jade => &jade::JADE,
    }
}

/// Color of a theme that is not on screen, to show what it looks like.
pub fn sample(theme: settings::Theme, color: Color) -> Rgba {
    color.of(palette_of(theme))
}

pub fn is_dark(theme: settings::Theme) -> bool {
    palette_of(theme).is_dark
}

pub fn install(theme: settings::Theme, cx: &mut App) -> anyhow::Result<()> {
    // naming the fonts before init skips a system font scan of about 200 ms
    let mut library: Theme = Theme::default();
    library.font_family = SharedString::from(UI_FONT);
    library.mono_font_family = SharedString::from(MONO_FONT);
    cx.set_global(library);
    gpui_component::init(cx);
    let light_theme: Rc<ThemeConfig> = ThemeRegistry::global(cx).default_light_theme().clone();
    let dark_theme: Rc<ThemeConfig> = ThemeRegistry::global(cx).default_dark_theme().clone();
    let library: &mut Theme = Theme::global_mut(cx);
    library.light_theme = light_theme;
    library.dark_theme = dark_theme;
    // even without the fonts
    apply(theme, cx);
    cx.text_system().add_fonts(vec![
        include_bytes!("../../assets/fonts/Inter-Regular.otf").as_slice().into(),
        include_bytes!("../../assets/fonts/Inter-SemiBold.otf").as_slice().into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-SemiBold.ttf").as_slice().into(),
    ])
}

/// Goes to the colors of a theme, unless they are already there. The first one of a start does not come from anywhere.
pub fn apply(theme: settings::Theme, cx: &mut App) {
    let chosen: &'static Palette = palette_of(theme);
    let shown: Option<&'static Palette> = cx.try_global::<Shown>().map(|shown| shown.chosen);
    if shown.is_some_and(|shown| std::ptr::eq(shown, chosen)) { return; }
    let fade: Task<()> = if shown.is_some() {
        // where the last fade was, when it did not end
        let before: Palette = palette().clone();
        motion::fade(cx, move |part, cx| show(before.toward(chosen, part), cx))
    } else {
        show(chosen.clone(), cx);
        Task::ready(())
    };
    cx.set_global(Shown { chosen, _fade: fade });
}

/// Calls `color` as the colors change. Only for what an editor or a page keeps: the rest reads its colors while drawing.
pub fn on_change<V: 'static>(cx: &mut Context<V>, color: impl FnMut(&mut V, &mut Context<V>) + 'static) {
    cx.observe_global::<Theme>(color).detach();
}

/// Draws everything again with these colors.
fn show(chosen: Palette, cx: &mut App) {
    let mode: ThemeMode = if chosen.is_dark { ThemeMode::Dark } else { ThemeMode::Light };
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = chosen;
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        let color = |value: Color| -> Hsla { rgb(value).into() };
        theme.font_family = SharedString::from(UI_FONT);
        theme.mono_font_family = SharedString::from(MONO_FONT);
        theme.font_size = FONT_SIZE;
        theme.mono_font_size = FONT_SIZE;
        theme.radius = CONTROL_RADIUS;
        theme.radius_lg = px(8.);
        theme.focus_ring = false;
        let colors: &mut gpui_component::ThemeColor = &mut theme.colors;
        colors.background = color(ISLAND);
        colors.foreground = color(TEXT);
        colors.border = color(CONTROL_BORDER);
        colors.input = color(CONTROL_BORDER);
        colors.ring = color(ACCENT);
        colors.caret = color(TEXT);
        colors.selection = color(TEXT_SELECTION);
        colors.muted = color(RAISED);
        colors.muted_foreground = color(TEXT_FAINT);
        colors.accent = color(SELECTION);
        colors.accent_foreground = color(TEXT);
        colors.popover = color(RAISED);
        colors.popover_foreground = color(TEXT);
        colors.primary = color(ACCENT);
        colors.primary_hover = color(ACCENT_HOVER);
        colors.primary_active = color(ACCENT_ACTIVE);
        colors.primary_foreground = color(ON_ACCENT);
        colors.button_primary = colors.primary;
        colors.button_primary_hover = colors.primary_hover;
        colors.button_primary_active = colors.primary_active;
        colors.button_primary_foreground = colors.primary_foreground;
        colors.secondary = color(ISLAND);
        colors.secondary_hover = color(CONTROL_HOVER);
        colors.secondary_active = color(CONTROL_ACTIVE);
        colors.secondary_foreground = color(TEXT);
        colors.danger = color(DANGER);
        colors.danger_hover = color(DANGER_HOVER);
        colors.danger_active = color(DANGER_ACTIVE);
        colors.danger_foreground = color(ON_ACCENT);
        colors.button_danger = colors.danger;
        colors.button_danger_hover = colors.danger_hover;
        colors.button_danger_active = colors.danger_active;
        colors.button_danger_foreground = colors.danger_foreground;
        colors.title_bar = color(WINDOW);
        colors.title_bar_border = color(WINDOW);
        colors.scrollbar = gpui::transparent_black();
        colors.scrollbar_thumb = color(THUMB);
        colors.scrollbar_thumb_hover = color(THUMB_HOVER);
        let mut highlights: HighlightTheme = (*theme.highlight_theme).clone();
        highlights.style.editor_background = Some(color(ISLAND));
        highlights.style.editor_gutter_background = Some(color(ISLAND));
        highlights.style.editor_active_line = Some(color(ACTIVE_LINE));
        theme.highlight_theme = Arc::new(highlights);
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: Rgba) -> f32 {
        let linear = |part: f32| if part <= 0.04045 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    /// As the guidelines for accessible pages count it, from 1 to 21.
    fn contrast(one: Rgba, other: Rgba) -> f32 {
        let (one, other): (f32, f32) = (luminance(one) + 0.05, luminance(other) + 0.05);
        one.max(other) / one.min(other)
    }

    #[test]
    fn every_theme_can_be_read() {
        let texts: [(&str, Color, f32); 12] = [
            ("text", TEXT, 7.),
            ("text_dim", TEXT_DIM, 3.9),
            ("text_faint", TEXT_FAINT, 2.8),
            ("link", LINK, 4.),
            ("green", GREEN, 4.),
            ("red", RED, 4.),
            ("modified", MODIFIED, 4.),
            ("yellow", YELLOW, 3.),
            ("purple", PURPLE, 4.),
            ("expert", EXPERT, 4.),
            ("code_comment", CODE_COMMENT, 3.),
            ("code_string", CODE_STRING, 4.),
        ];
        let backgrounds: [(&str, Color); 3] = [("window", WINDOW), ("island", ISLAND), ("raised", RAISED)];
        let over: [(&str, Color, Color, f32); 5] = [
            ("on_accent over accent", ON_ACCENT, ACCENT, 3.),
            ("on_accent over danger", ON_ACCENT, DANGER, 3.),
            ("on_accent over done", ON_ACCENT, DONE, 3.),
            ("text over selection", TEXT, SELECTION, 4.5),
            ("text over text_selection", TEXT, TEXT_SELECTION, 4.5),
        ];
        for theme in settings::Theme::ALL {
            let palette: &Palette = palette_of(theme);
            let check = |what: &str, one: Color, other: Color, least: f32| {
                let contrast: f32 = contrast(one.of(palette), other.of(palette));
                assert!(contrast >= least, "{what} in {}: {contrast}", theme.name());
            };
            for (text, color, least) in texts {
                for (background, under) in backgrounds {
                    check(&format!("{text} over {background}"), color, under, least);
                }
            }
            for (what, one, other, least) in over {
                check(what, one, other, least);
            }
        }
    }

    #[test]
    fn a_fade_goes_from_a_theme_to_the_other() {
        let (from, to): (Palette, Palette) = (graphite::GRAPHITE, quartz::QUARTZ);
        let (start, end): (Palette, Palette) = (from.toward(&to, 0.), from.toward(&to, 1.));
        assert_eq!((start.window, start.filled, start.is_dark), (from.window, from.filled, true));
        assert_eq!((end.window, end.filled, end.is_dark), (to.window, to.filled, false));
        assert_eq!(blend(0x00ff1000, 0xff001020, 0.5), 0x80801010);
    }
}
