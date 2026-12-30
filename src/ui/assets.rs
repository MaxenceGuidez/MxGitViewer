use gpui::{AssetSource, Result, SharedString};
use gpui_kit_assets::AllAssets;
use std::borrow::Cow;

/// Icons drawn for this application, over the ones of the library.
const ICONS: [(&str, &[u8]); 12] = [
    ("icons/archive-arrow.svg", include_bytes!("../../assets/icons/archive-arrow.svg")),
    ("icons/archive-box.svg", include_bytes!("../../assets/icons/archive-box.svg")),
    ("icons/archive-lid.svg", include_bytes!("../../assets/icons/archive-lid.svg")),
    ("icons/branch-dot.svg", include_bytes!("../../assets/icons/branch-dot.svg")),
    ("icons/diff-arrows.svg", include_bytes!("../../assets/icons/diff-arrows.svg")),
    ("icons/fetch-arrow.svg", include_bytes!("../../assets/icons/fetch-arrow.svg")),
    ("icons/fetch-cloud.svg", include_bytes!("../../assets/icons/fetch-cloud.svg")),
    ("icons/half-down.svg", include_bytes!("../../assets/icons/half-down.svg")),
    ("icons/half-up.svg", include_bytes!("../../assets/icons/half-up.svg")),
    ("icons/view-editor.svg", include_bytes!("../../assets/icons/view-editor.svg")),
    ("icons/view-preview.svg", include_bytes!("../../assets/icons/view-preview.svg")),
    ("icons/view-split.svg", include_bytes!("../../assets/icons/view-split.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ICONS.iter().find(|(name, _)| *name == path) {
            Some((_, icon)) => Ok(Some(Cow::Borrowed(icon))),
            None => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}
