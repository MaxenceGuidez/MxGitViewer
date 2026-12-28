use super::theme::*;
use gpui::{
    AnyElement, Div, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, Svg, div, prelude::FluentBuilder as _, px, rgb, svg,
};
use gpui_component::tooltip::Tooltip;
use mx_git_viewer::git::status::{ChangeKind, FileChange};

pub fn icon(name: &str, size: impl Into<Pixels>, color: impl Into<Hsla>) -> Svg {
    svg().path(format!("icons/{name}.svg")).size(size.into()).flex_none().text_color(color.into())
}

pub fn icon_button(id: impl Into<ElementId>, name: &str, tooltip: impl Into<SharedString>, is_enabled: bool) -> Stateful<Div> {
    let tooltip: SharedString = tooltip.into();
    let color: u32 = if is_enabled { TEXT } else { 0x55585e };
    div()
        .id(id)
        .flex()
        .flex_none()
        .size(px(26.))
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .when(is_enabled, |button| button.hover(|style| style.bg(rgb(0x393b40))).active(|style| style.bg(rgb(0x43454a))))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(icon(name, px(15.), rgb(color)))
}

pub fn separator() -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx(px(4.)).bg(rgb(CONTROL_BORDER))
}

pub fn toolbar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(TOOLBAR_HEIGHT)
        .px(px(6.))
        .gap(px(2.))
        .border_b_1()
        .border_color(rgb(BORDER))
}

pub fn chevron(is_open: bool) -> Svg {
    icon(if is_open { "chevron-down" } else { "chevron-right" }, px(14.), rgb(TEXT_DIM))
}

pub fn empty_state(message: impl Into<SharedString>) -> Div {
    div().flex().size_full().items_center().justify_center().text_color(rgb(TEXT_FAINT)).child(message.into())
}

fn badge(label: &'static str, background: u32, color: u32) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(16.))
        .h(px(14.))
        .rounded(px(2.5))
        .bg(rgb(background))
        .text_color(rgb(color))
        .text_size(px(8.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label)
        .into_any_element()
}

/// Icon telling the file type apart at a glance.
pub fn file_icon(change: &FileChange) -> AnyElement {
    let name: &str = change.file_name();
    let extension: String = name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default();
    let glyph = |name: &str, color: u32| icon(name, px(15.), rgb(color)).into_any_element();
    match extension.as_str() {
        "ts" | "mts" | "cts" => badge("TS", 0x2f7fd1, 0xffffff),
        "js" | "mjs" | "cjs" => badge("JS", 0xe5c84b, 0x26282c),
        "tsx" | "jsx" => glyph("atom", 0x4fc3e8),
        "cs" => badge("C#", 0x7a4fd0, 0xffffff),
        "rs" => badge("RS", 0xc8693a, 0xffffff),
        "py" => badge("PY", 0x3f7cac, 0xffe07a),
        "go" => badge("GO", 0x39a9c9, 0xffffff),
        "java" | "kt" | "kts" => badge("JV", 0xc95c3c, 0xffffff),
        "c" | "h" => badge("C", 0x4f7fc0, 0xffffff),
        "cpp" | "hpp" | "cc" => badge("C+", 0x4f7fc0, 0xffffff),
        "php" => badge("PH", 0x7377ad, 0xffffff),
        "html" | "vue" | "svelte" => glyph("code-xml", 0xe0803f),
        "css" | "scss" | "less" => glyph("palette", 0x5aa9e6),
        "json" | "yml" | "yaml" | "toml" | "xml" | "ini" | "env" | "lock" => glyph("braces", 0xc9a75a),
        "md" | "txt" | "rst" => glyph("file-text", 0x9aa0a8),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "psd" | "tga" => glyph("image", 0x73bd79),
        "mp3" | "wav" | "ogg" => glyph("music", 0xb086e8),
        "ttf" | "otf" | "woff" | "woff2" => glyph("type", 0x9aa0a8),
        "sh" | "ps1" | "bat" | "cmd" => glyph("terminal", 0x73bd79),
        "sql" | "db" => glyph("database", 0xc9a75a),
        "unity" | "prefab" | "asset" | "mat" | "meta" => glyph("box", 0x9aa0a8),
        _ => glyph("file", 0x9aa0a8),
    }
}

pub fn file_label(change: &FileChange) -> Div {
    div()
        .flex_none()
        .text_color(change_color(change.kind))
        .when(change.kind == ChangeKind::Deleted, |label| label.line_through())
        .child(change.file_name().to_owned())
}

pub fn open_in_explorer(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg("/select,").arg(path).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
    }
}
