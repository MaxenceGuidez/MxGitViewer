use gpui::{AssetSource, Result, SharedString};
use gpui_kit_assets::AllAssets;
use std::borrow::Cow;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            "icons/diff-arrows.svg" => Ok(Some(Cow::Borrowed(include_bytes!("../../assets/icons/diff-arrows.svg")))),
            _ => AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        AllAssets.list(path)
    }
}
