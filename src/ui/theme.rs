use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use gpui::{App, Hsla, Pixels, Rgba, SharedString, hsla, px, rgb};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeConfig, ThemeRegistry, ThemeMode};
use mx_git_viewer::git::refs::RefKind;
use mx_git_viewer::git::status::ChangeKind;

pub const WINDOW: u32 = 0x26282c;
pub const ISLAND: u32 = 0x191a1c;
pub const RAISED: u32 = 0x2b2d30;
pub const BORDER: u32 = 0x2d2e33;
pub const CONTROL_BORDER: u32 = 0x40434a;
pub const TEXT: u32 = 0xd1d3d9;
pub const TEXT_DIM: u32 = 0x868a91;
pub const TEXT_FAINT: u32 = 0x6f737a;
pub const ACCENT: u32 = 0x3871e1;
pub const ACCENT_HOVER: u32 = 0x4a80ea;
/// Lines of the latest commit in a blame, over the background. Older ones are fainter.
pub const BLAME_LATEST: u32 = 0x3871e14d;
pub const LINK: u32 = 0x70aeff;
pub const SELECTION: u32 = 0x2a4371;
pub const SELECTION_INACTIVE: u32 = 0x33353b;
pub const HOVER: u32 = 0x26282c;
pub const CONTROL_HOVER: u32 = 0x393b40;
pub const CONTROL_ACTIVE: u32 = 0x43454a;
pub const FOLDER: u32 = 0xb4b8bf;
pub const IGNORED: u32 = 0x8f7f4b;
pub const IN_HEAD: u32 = 0x1d2336;
pub const IN_HEAD_HOVER: u32 = 0x2d3344;

pub const GREEN: u32 = 0x73bd79;
pub const RED: u32 = 0xe0716c;
pub const RED_TINT: u32 = 0xe0716c1c;
pub const YELLOW: u32 = 0xf5d273;
/// Contents that are the same on both sides.
pub const BLUE_TINT: u32 = 0x70aeff24;
/// Files from outside of the repository.
pub const ORANGE: u32 = 0xe8a25c;
pub const ORANGE_TINT: u32 = 0xe8a25c1c;
pub const ORANGE_HOVER: u32 = 0xe8a25c2e;
pub const ORANGE_ACTIVE: u32 = 0x4a3a2b;
pub const PURPLE: u32 = 0xb086e8;
/// What only the expert interface does.
pub const EXPERT: u32 = 0xff7ebd;
pub const EXPERT_TINT: u32 = 0xff7ebd1c;
pub const REF_GREEN: u32 = 0x5da963;
pub const TAG_GREY: u32 = 0x9aa0a8;
/// A tag that a server has too.
pub const TAG_BLUE: u32 = 0x5a9cf8;

pub const DIFF_ADDED: u32 = 0x1f3427;
pub const DIFF_REMOVED: u32 = 0x3a2326;
pub const DIFF_CHANGED: u32 = 0x1e2f49;
pub const DIFF_CHANGED_WORD: u32 = 0x2f5187;
pub const DIFF_EMPTY: u32 = 0x1f2023;
pub const CONFLICT: u32 = 0x3f2528;
pub const CONFLICT_WORD: u32 = 0x6f363b;
/// Lines of a conflict that has its answer.
pub const RESOLVED: u32 = 0x1f3427;

/// Behind what a search finds, the same as in the editor of the library.
pub const FOUND: u32 = 0x525865;
pub const FOUND_CURRENT: u32 = 0x2e4d89;

/// Buttons that cannot be used now.
pub const DISABLED: u32 = 0x5a5d63;
/// Behind the check of a button whose work is done.
pub const DONE: u32 = 0x3f7a45;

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

pub fn change_color(kind: ChangeKind) -> Rgba {
    rgb(match kind {
        ChangeKind::Modified | ChangeKind::Renamed => LINK,
        ChangeKind::Added => GREEN,
        ChangeKind::Deleted => TEXT_FAINT,
        ChangeKind::Conflicted => RED,
        ChangeKind::Untracked => 0xd5756c,
    })
}

/// Color of the label of a ref. `YELLOW` tells where the user is.
pub fn ref_color(kind: RefKind) -> u32 {
    match kind {
        RefKind::Local => REF_GREEN,
        RefKind::Remote => PURPLE,
        RefKind::Tag | RefKind::Stash => TAG_GREY,
    }
}

pub fn tag_color(is_sent: bool) -> u32 {
    if is_sent { TAG_BLUE } else { TAG_GREY }
}

/// Lane colors: the first one is the main branch, others are spread around it.
pub fn lane_color(index: u16) -> Hsla {
    const HUES: [f32; 10] = [250., 276., 212., 330., 160., 24., 190., 300., 45., 120.];
    hsla(HUES[index as usize % HUES.len()] / 360., 0.52, 0.58, 1.)
}

pub fn install(cx: &mut App) -> anyhow::Result<()> {
    // naming the fonts before init skips a system font scan of about 200 ms
    let mut theme: Theme = Theme::default();
    theme.font_family = SharedString::from(UI_FONT);
    theme.mono_font_family = SharedString::from(MONO_FONT);
    cx.set_global(theme);
    gpui_component::init(cx);
    let dark_theme: Rc<ThemeConfig> = ThemeRegistry::global(cx).default_dark_theme().clone();
    Theme::global_mut(cx).dark_theme = dark_theme;
    cx.text_system().add_fonts(vec![
        include_bytes!("../../assets/fonts/Inter-Regular.otf").as_slice().into(),
        include_bytes!("../../assets/fonts/Inter-SemiBold.otf").as_slice().into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf").as_slice().into(),
        include_bytes!("../../assets/fonts/JetBrainsMono-SemiBold.ttf").as_slice().into(),
    ])?;
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        let color = |value: u32| -> Hsla { rgb(value).into() };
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
        colors.selection = color(0x2e4d89);
        colors.muted = color(RAISED);
        colors.muted_foreground = color(TEXT_FAINT);
        colors.accent = color(SELECTION);
        colors.accent_foreground = color(TEXT);
        colors.popover = color(RAISED);
        colors.popover_foreground = color(TEXT);
        colors.primary = color(ACCENT);
        colors.primary_hover = color(ACCENT_HOVER);
        colors.primary_active = color(0x2f62c7);
        colors.primary_foreground = color(0xffffff);
        colors.button_primary = colors.primary;
        colors.button_primary_hover = colors.primary_hover;
        colors.button_primary_active = colors.primary_active;
        colors.button_primary_foreground = colors.primary_foreground;
        colors.secondary = color(ISLAND);
        colors.secondary_hover = color(CONTROL_HOVER);
        colors.secondary_active = color(CONTROL_ACTIVE);
        colors.secondary_foreground = color(TEXT);
        colors.danger = color(0xc94f4f);
        colors.danger_hover = color(0xdb5c5c);
        colors.danger_active = color(0xb04343);
        colors.danger_foreground = color(0xffffff);
        colors.title_bar = color(WINDOW);
        colors.title_bar_border = color(WINDOW);
        colors.scrollbar = gpui::transparent_black();
        colors.scrollbar_thumb = color(0x4b4d52);
        colors.scrollbar_thumb_hover = color(0x5d6066);
        let mut highlights: HighlightTheme = (*theme.highlight_theme).clone();
        highlights.style.editor_background = Some(color(ISLAND));
        highlights.style.editor_gutter_background = Some(color(ISLAND));
        highlights.style.editor_active_line = Some(color(0x212326));
        theme.highlight_theme = Arc::new(highlights);
    });
    Ok(())
}
