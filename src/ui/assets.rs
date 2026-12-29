use gpui::{AssetSource, Result, SharedString};
use gpui_kit_assets::AllAssets;
use std::borrow::Cow;

/// Icons drawn for this application, over the ones of the library.
const ICONS: [(&str, &[u8]); 4] = [
    ("icons/diff-arrows.svg", include_bytes!("../../assets/icons/diff-arrows.svg")),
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
