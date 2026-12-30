//! Decodes pictures of any kind to what is drawn on screen.

mod avif;
mod photoshop;
#[cfg(windows)]
mod windows;

use crate::logs;
use anyhow::{Result, bail};
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::Orientation;
use image::{AnimationDecoder, Delay, DynamicImage, Frame, Frames, ImageDecoder as _, ImageFormat, ImageReader, RgbaImage};
use image_dds::ddsfile::Dds;
use jxl_oxide::integration::JxlDecoder;
use std::io::Cursor;

pub const EXTENSIONS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "dib", "ico", "tif", "tiff", "tga", "dds", "exr",
    "hdr", "pbm", "pgm", "ppm", "pnm", "pam", "qoi", "ff", "psd", "psb", "avif", "jxl",
    // read with the codecs of Windows
    "heic", "heif", "hif", "jxr", "wdp", "hdp", "dng", "cr2", "cr3", "nef", "arw", "orf", "rw2", "raf", "pef", "srw",
];

/// Largest side of what is sent to the graphics card.
const MAX_SIDE: u32 = 4096;
/// Smaller copies are not worth making.
const MIN_SIDE: u32 = 256;
/// Pixels of an animation, all frames included. Longer ones stay on their first frame.
const MAX_ANIMATED_PIXELS: u64 = 48_000_000;

/// A picture described by a text, that can be read both ways.
pub fn is_vector(path: &str) -> bool {
    matches!(extension(path).as_str(), "svg" | "svgz")
}

pub fn is_image(path: &str) -> bool {
    is_vector(path) || EXTENSIONS.contains(&extension(path).as_str())
}

fn extension(path: &str) -> String {
    let name: &str = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default()
}

/// Several frames when it is animated.
pub struct Decoded {
    pub frames: Vec<Frame>,
    pub width: u32,
    pub height: u32,
}

fn is_jpeg_xl(content: &[u8]) -> bool {
    content.starts_with(b"\xff\x0a") || content.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

/// Decodes anything but vector pictures.
pub fn decode(path: &str, content: &[u8]) -> Result<Decoded> {
    // some decoders give up on damaged files with a panic
    logs::expect_panics(|| std::panic::catch_unwind(|| decode_any(path, content))).unwrap_or_else(|_| bail!("This image cannot be read"))
}

/// Size of a picture, read without decoding it. None when it is not one, or not a common one.
pub fn dimensions(content: &[u8]) -> Option<(u32, u32)> {
    let reader: ImageReader<Cursor<&[u8]>> = ImageReader::new(Cursor::new(content)).with_guessed_format().ok()?;
    reader.format()?;
    reader.into_dimensions().ok()
}

fn decode_any(path: &str, content: &[u8]) -> Result<Decoded> {
    if photoshop::is_photoshop(content) { return photoshop::decode(content).map(still); }
    if is_jpeg_xl(content) {
        // its numbers are already the ones of a screen
        return Ok(still(DynamicImage::from_decoder(JxlDecoder::new(Cursor::new(content))?)?.into_rgba8()));
    }
    let format: Option<ImageFormat> =
        image::guess_format(content).ok().or_else(|| ImageFormat::from_extension(extension(path)));
    let error: anyhow::Error = match format.map(|format| decode_as(format, content)) {
        Some(Ok(decoded)) => return Ok(decoded),
        Some(Err(error)) => error.context("This image cannot be read"),
        None => anyhow::anyhow!("Windows has no codec for this image"),
    };
    #[cfg(windows)]
    if let Ok(image) = windows::decode(content) { return Ok(still(image)); }
    Err(error)
}

fn decode_as(format: ImageFormat, content: &[u8]) -> Result<Decoded> {
    if format == ImageFormat::Avif { return avif::decode(content).map(still); }
    if format == ImageFormat::Dds {
        return Ok(still(image_dds::image_from_dds(&Dds::read(content)?, 0)?));
    }
    let data = || Cursor::new(content);
    let animation: Option<Vec<Frame>> = match format {
        ImageFormat::Gif => animated(GifDecoder::new(data())?.into_frames()),
        ImageFormat::WebP => {
            let decoder: WebPDecoder<Cursor<&[u8]>> = WebPDecoder::new(data())?;
            if decoder.has_animation() { animated(decoder.into_frames()) } else { None }
        }
        ImageFormat::Png => {
            let decoder: PngDecoder<Cursor<&[u8]>> = PngDecoder::new(data())?;
            if decoder.is_apng()? { animated(decoder.apng()?.into_frames()) } else { None }
        }
        _ => None,
    };
    if let Some(frames) = animation {
        let (width, height): (u32, u32) = frames[0].buffer().dimensions();
        return Ok(Decoded { frames, width, height });
    }
    let mut decoder = ImageReader::with_format(data(), format).into_decoder()?;
    let orientation: Orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image: DynamicImage = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(still(match image {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => from_linear(image),
        image => image.into_rgba8(),
    }))
}

/// Frames of an animation, unless there is only one or they take too much room.
fn animated(frames: Frames<'_>) -> Option<Vec<Frame>> {
    let mut kept: Vec<Frame> = Vec::new();
    let mut pixels: u64 = 0;
    for frame in frames {
        // a damaged end does not hide what comes before
        let Ok(frame) = frame else { break };
        let (width, height): (u32, u32) = frame.buffer().dimensions();
        pixels += u64::from(width) * u64::from(height);
        if pixels > MAX_ANIMATED_PIXELS { return None; }
        kept.push(frame);
    }
    (kept.len() > 1).then_some(kept)
}

fn still(image: RgbaImage) -> Decoded {
    let (width, height): (u32, u32) = image.dimensions();
    Decoded { frames: vec![Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(0, 1))], width, height }
}

/// Brings the light values of high dynamic range pictures to what a screen shows.
fn from_linear(image: DynamicImage) -> RgbaImage {
    let image: image::Rgba32FImage = image.into_rgba32f();
    let (width, height): (u32, u32) = image.dimensions();
    let bytes: Vec<u8> = image
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[red, green, blue, alpha]| {
            [screen_value(red), screen_value(green), screen_value(blue), (alpha * 255.) as u8]
        })
        .collect();
    RgbaImage::from_raw(width, height, bytes).expect("four bytes per pixel")
}

fn screen_value(light: f32) -> u8 {
    (light.clamp(0., 1.).powf(1. / 2.2) * 255. + 0.5) as u8
}

pub fn is_transparent(image: &RgbaImage) -> bool {
    image.as_raw().as_chunks::<4>().0.iter().any(|pixel| pixel[3] < 255)
}

/// The picture and smaller copies of it, each half the size of the one before. The graphics card alone would only look at
/// a few of the pixels of a large picture shown small.
pub fn levels(image: RgbaImage) -> Vec<RgbaImage> {
    let mut levels: Vec<RgbaImage> = Vec::new();
    let mut current: RgbaImage = image;
    loop {
        let side: u32 = current.width().max(current.height());
        if side <= MIN_SIDE {
            levels.push(current);
            return levels;
        }
        let next: RgbaImage = halved(&current);
        if side <= MAX_SIDE {
            levels.push(current);
        }
        current = next;
    }
}

fn halved(image: &RgbaImage) -> RgbaImage {
    let (width, height): (usize, usize) = (image.width() as usize, image.height() as usize);
    let (half_width, half_height): (usize, usize) = ((width / 2).max(1), (height / 2).max(1));
    let source: &[u8] = image.as_raw();
    let mut bytes: Vec<u8> = Vec::with_capacity(half_width * half_height * 4);
    for y in 0..half_height {
        let rows: [usize; 2] = [y * 2, (y * 2 + 1).min(height - 1)];
        for x in 0..half_width {
            let columns: [usize; 2] = [x * 2, (x * 2 + 1).min(width - 1)];
            let mut color: [u32; 3] = [0; 3];
            let mut alpha: u32 = 0;
            for row in rows {
                for column in columns {
                    let start: usize = (row * width + column) * 4;
                    let pixel: &[u8] = &source[start..start + 4];
                    let weight: u32 = u32::from(pixel[3]);
                    alpha += weight;
                    for (total, &value) in color.iter_mut().zip(pixel) {
                        // hidden colors must not bleed on the edges
                        *total += u32::from(value) * weight;
                    }
                }
            }
            let average = |total: u32| (total + alpha / 2).checked_div(alpha).unwrap_or(0) as u8;
            bytes.extend([average(color[0]), average(color[1]), average(color[2]), ((alpha + 2) / 4) as u8]);
        }
    }
    RgbaImage::from_raw(half_width as u32, half_height as u32, bytes).expect("four bytes per pixel")
}

/// Repeats every pixel, so that the ones of an icon can be told apart.
pub fn enlarged(image: &RgbaImage, times: u32) -> RgbaImage {
    RgbaImage::from_fn(image.width() * times, image.height() * times, |x, y| *image.get_pixel(x / times, y / times))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn encoded(image: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut content: Cursor<Vec<u8>> = Cursor::new(Vec::new());
        image.write_to(&mut content, format).expect("the format can be written");
        content.into_inner()
    }

    #[test]
    fn images_are_known_by_their_extension() {
        assert!(["a/b.PNG", "logo.svg", "Layers.psd", "photo.heic"].into_iter().all(is_image));
        assert!(!["png", "a.png/readme", "main.rs", ""].into_iter().any(is_image));
    }

    #[test]
    fn formats_are_told_by_their_content_first() -> Result<()> {
        let image: RgbaImage = RgbaImage::from_pixel(3, 2, Rgba([200, 100, 50, 255]));
        use ImageFormat::{Bmp, Png, Qoi, Tga, Tiff, WebP};
        for format in [Png, WebP, Tiff, Bmp, Qoi, Tga] {
            let decoded: Decoded = decode("picture.tga", &encoded(&image, format))?;
            assert_eq!((decoded.width, decoded.height, decoded.frames.len()), (3, 2, 1), "{format:?}");
            assert_eq!(*decoded.frames[0].buffer(), image, "{format:?}");
        }
        assert!(decode("picture.png", b"not a picture").is_err());
        Ok(())
    }

    #[test]
    fn recent_formats_are_read() -> Result<()> {
        for content in [&include_bytes!("samples/red.avif")[..], include_bytes!("samples/red.jxl")] {
            let decoded: Decoded = decode("red", content)?;
            assert_eq!((decoded.width, decoded.height), (16, 16));
            let Rgba([red, green, blue, alpha]) = *decoded.frames[0].buffer().get_pixel(8, 8);
            assert!(red.abs_diff(200) < 4 && green.abs_diff(40) < 4 && blue.abs_diff(40) < 4 && alpha == 255);
            // the last bytes may be missed without any harm
            assert!((0..content.len() / 2).all(|length| decode("red", &content[..length]).is_err()));
        }
        Ok(())
    }

    #[test]
    fn animations_keep_their_frames() -> Result<()> {
        let mut content: Vec<u8> = Vec::new();
        let frames = [10, 200].map(|red| Frame::new(RgbaImage::from_pixel(4, 4, Rgba([red, 0, 0, 255]))));
        image::codecs::gif::GifEncoder::new(&mut content).encode_frames(frames)?;
        assert_eq!(decode("a.gif", &content)?.frames.len(), 2);
        Ok(())
    }

    #[test]
    fn hidden_colors_do_not_bleed() {
        let image: RgbaImage = RgbaImage::from_fn(300, 300, |x, _| match x % 2 {
            0 => Rgba([255, 0, 0, 255]),
            _ => Rgba([0, 255, 0, 0]),
        });
        let levels: Vec<RgbaImage> = levels(image);
        assert_eq!(levels.iter().map(RgbaImage::width).collect::<Vec<u32>>(), [300, 150]);
        assert_eq!(*levels[1].get_pixel(10, 10), Rgba([255, 0, 0, 128]));
    }

    #[test]
    fn a_line_of_pixels_keeps_its_height() {
        let sizes: Vec<(u32, u32)> =
            levels(RgbaImage::new(5000, 1)).iter().map(RgbaImage::dimensions).collect();
        assert_eq!(sizes, [(2500, 1), (1250, 1), (625, 1), (312, 1), (156, 1)]);
    }
}
