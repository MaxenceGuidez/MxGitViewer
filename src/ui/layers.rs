//! Drawings of several colors: the graphics card only keeps the shape of an icon, so each color is a layer.

use super::theme::{Color, rgb};
use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels, SharedString, Style,
    TransformationMatrix, Window, size,
};
use std::panic::Location;

#[derive(Clone, Copy)]
pub struct Layer {
    pub path: &'static str,
    pub content: &'static [u8],
    pub color: Color,
}

/// Layers over each other, the first one at the back.
pub type Drawing = &'static [Layer];

/// Color of a logo, which no theme changes.
pub const fn brand(color: u32) -> Color {
    Color::Fixed(color)
}

/// Drawings of a folder of `assets/icons`, each one with its color.
macro_rules! drawing {
    ($folder:literal, $($name:literal $color:expr),+) => {
        &[$($crate::ui::layers::Layer {
            path: concat!("icons/", $folder, "/", $name, ".svg"),
            content: include_bytes!(concat!("../../assets/icons/", $folder, "/", $name, ".svg")),
            color: $color,
        }),+]
    };
}
pub(super) use drawing;

/// Paints the layers without an element for each of them.
pub struct Layers {
    pub drawing: Drawing,
    pub size: Pixels,
}

impl Element for Layers {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style: Style = Style { size: size(self.size.into(), self.size.into()), flex_shrink: 0., ..Style::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for layer in self.drawing {
            let path: SharedString = SharedString::new_static(layer.path);
            let color: gpui::Hsla = rgb(layer.color).into();
            let _ = window.paint_svg(bounds, path, Some(layer.content), TransformationMatrix::unit(), color, cx);
        }
    }
}
