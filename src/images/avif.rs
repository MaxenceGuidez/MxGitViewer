//! AVIF pictures, which Windows only reads with an extension of the Microsoft Store.

use anyhow::{Context as _, Result, ensure};
use avif_parse::AvifData;
use image::RgbaImage;
use re_rav1d::dav1d::pixel::{MatrixCoefficients, YUVRange};
use re_rav1d::dav1d::{Decoder, Picture, PixelLayout, Plane, PlanarImageComponent, Settings};

pub fn decode(content: &[u8]) -> Result<RgbaImage> {
    let data: AvifData = AvifData::from_reader(&mut &*content)?;
    let mut image: RgbaImage = colors(&first_picture(data.primary_item.to_vec())?)?;
    let Some(alpha) = data.alpha_item else { return Ok(image) };
    let alpha: Picture = first_picture(alpha.to_vec())?;
    ensure!((alpha.width(), alpha.height()) == image.dimensions(), "The transparency of this image has another size");
    let samples: Samples = Samples::new(&alpha, PlanarImageComponent::Y);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let alpha: f32 = samples.at(x as usize, y as usize);
        if data.premultiplied_alpha && alpha > 0. {
            for color in &mut pixel.0[..3] {
                *color = (f32::from(*color) / alpha).min(255.) as u8;
            }
        }
        pixel.0[3] = to_byte(alpha);
    }
    Ok(image)
}

fn first_picture(data: Vec<u8>) -> Result<Picture> {
    let mut settings: Settings = Settings::new();
    // a picture comes out as soon as its data is in
    settings.set_max_frame_delay(1);
    let mut decoder: Decoder = Decoder::with_settings(&settings)?;
    if let Err(error) = decoder.send_data(data, None, None, None) {
        ensure!(error.is_again(), error);
    }
    loop {
        match decoder.get_picture() {
            Ok(picture) => return Ok(picture),
            // fails once everything was sent without any picture
            Err(error) if error.is_again() => decoder.send_pending_data().context("The image is incomplete")?,
            Err(error) => return Err(error.into()),
        }
    }
}

/// Plane of a picture, read as numbers from 0 to 1.
struct Samples {
    plane: Plane,
    stride: usize,
    is_wide: bool,
    largest: f32,
}

impl Samples {
    fn new(picture: &Picture, component: PlanarImageComponent) -> Self {
        let bits: usize = picture.bits_per_component().map_or(8, |bits| bits.0);
        Self {
            plane: picture.plane(component),
            stride: picture.stride(component) as usize,
            is_wide: bits > 8,
            largest: ((1_u32 << bits) - 1) as f32,
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        let row: usize = y * self.stride;
        let value: u16 = match self.is_wide {
            true => u16::from_le_bytes([self.plane[row + x * 2], self.plane[row + x * 2 + 1]]),
            false => self.plane[row + x].into(),
        };
        f32::from(value) / self.largest
    }
}

/// Weights of red and blue in the brightness.
fn weights(picture: &Picture) -> (f32, f32) {
    match picture.matrix_coefficients() {
        MatrixCoefficients::BT709 => (0.2126, 0.0722),
        MatrixCoefficients::BT2020NonConstantLuminance | MatrixCoefficients::BT2020ConstantLuminance => (0.2627, 0.0593),
        _ => (0.299, 0.114),
    }
}

fn colors(picture: &Picture) -> Result<RgbaImage> {
    let (width, height): (u32, u32) = (picture.width(), picture.height());
    let layout: PixelLayout = picture.pixel_layout();
    let (narrow, short): (usize, usize) = match layout {
        PixelLayout::I420 => (1, 1),
        PixelLayout::I422 => (1, 0),
        PixelLayout::I400 | PixelLayout::I444 => (0, 0),
    };
    let light: Samples = Samples::new(picture, PlanarImageComponent::Y);
    let tints: Option<[Samples; 2]> = (layout != PixelLayout::I400)
        .then(|| [PlanarImageComponent::U, PlanarImageComponent::V].map(|component| Samples::new(picture, component)));
    let is_limited: bool = picture.color_range() == YUVRange::Limited;
    // both ranges are given for 8 bits, whatever the depth
    let (black, light_range, tint_range): (f32, f32, f32) =
        if is_limited { (16. / 255., 219. / 255., 224. / 255.) } else { (0., 1., 1.) };
    let is_rgb: bool = picture.matrix_coefficients() == MatrixCoefficients::Identity;
    let (red_weight, blue_weight): (f32, f32) = weights(picture);

    let mut bytes: Vec<u8> = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let brightness: f32 = (light.at(x, y) - black) / light_range;
            let color: [f32; 3] = match &tints {
                None => [brightness; 3],
                Some([u, v]) => {
                    let [u, v]: [f32; 2] = [u, v].map(|samples| samples.at(x >> narrow, y >> short));
                    if is_rgb {
                        [(v - black) / light_range, brightness, (u - black) / light_range]
                    } else {
                        let [blue, red]: [f32; 2] = [u, v].map(|tint| (tint - 128. / 255.) / tint_range);
                        let red: f32 = brightness + 2. * (1. - red_weight) * red;
                        let blue: f32 = brightness + 2. * (1. - blue_weight) * blue;
                        let green: f32 =
                            (brightness - red_weight * red - blue_weight * blue) / (1. - red_weight - blue_weight);
                        [red, green, blue]
                    }
                }
            };
            bytes.extend(color.map(to_byte));
            bytes.push(255);
        }
    }
    RgbaImage::from_raw(width, height, bytes).context("The image is damaged")
}

fn to_byte(value: f32) -> u8 {
    // the conversion keeps the value within bounds
    (value * 255. + 0.5) as u8
}
