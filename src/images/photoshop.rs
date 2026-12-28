//! Photoshop documents, from the flattened picture they are saved with.

use anyhow::{Context as _, Result, bail, ensure};
use image::RgbaImage;

const SIGNATURE: &[u8] = b"8BPS";
const MAX_PIXELS: usize = 128 * 1024 * 1024;

const GRAYSCALE: u16 = 1;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;
const DUOTONE: u16 = 8;

pub fn is_photoshop(content: &[u8]) -> bool {
    content.starts_with(SIGNATURE)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (taken, rest): (&[u8], &[u8]) = self.0.split_at_checked(length).context("The document is incomplete")?;
        self.0 = rest;
        Ok(taken)
    }

    fn number(&mut self, length: usize) -> Result<usize> {
        Ok(self.take(length)?.iter().fold(0, |number, &byte| number << 8 | usize::from(byte)))
    }

    fn short(&mut self) -> Result<u16> {
        Ok(self.number(2)? as u16)
    }

    /// Part that starts with its own length, itself of a given length.
    fn section(&mut self, length: usize) -> Result<&'a [u8]> {
        let size: usize = self.number(length)?;
        self.take(size)
    }
}

pub fn decode(content: &[u8]) -> Result<RgbaImage> {
    let mut reader: Reader<'_> = Reader(content);
    reader.take(SIGNATURE.len())?;
    let is_large: bool = reader.short()? == 2;
    reader.take(6)?;
    let channels: usize = reader.number(2)?;
    let height: usize = reader.number(4)?;
    let width: usize = reader.number(4)?;
    let depth: usize = reader.number(2)?;
    let mode: u16 = reader.short()?;
    let pixels: usize = width.checked_mul(height).filter(|&pixels| pixels <= MAX_PIXELS).context("The document is too large")?;
    let sample: usize = match depth {
        8 | 16 => depth / 8,
        _ => bail!("Documents with {depth} bits per channel cannot be read"),
    };
    let colors: usize = match mode {
        GRAYSCALE | INDEXED | DUOTONE => 1,
        RGB => 3,
        CMYK => 4,
        _ => bail!("The color mode of this document cannot be read"),
    };
    ensure!(channels >= colors && channels <= 56, "The document is damaged");
    let palette: &[u8] = reader.section(4)?;
    ensure!(mode != INDEXED || palette.len() >= 768, "The document is damaged");
    reader.section(4)?;
    let layers: &[u8] = reader.section(if is_large { 8 } else { 4 })?;
    let has_alpha: bool = channels > colors && has_merged_transparency(layers, is_large);

    let wanted: usize = colors + usize::from(has_alpha);
    let planes: Vec<Vec<u8>> = read_planes(&mut reader, channels, wanted, width * sample, height, is_large)?;
    // the first byte of a sample is the one that matters
    let value = |plane: usize, index: usize| planes[plane][index * sample];
    let mut bytes: Vec<u8> = Vec::with_capacity(pixels * 4);
    for index in 0..pixels {
        let color: [u8; 3] = match mode {
            RGB => [value(0, index), value(1, index), value(2, index)],
            // inks are stored inverted
            CMYK => [0, 1, 2].map(|ink| (u32::from(value(ink, index)) * u32::from(value(3, index)) / 255) as u8),
            INDEXED => [0, 256, 512].map(|start| palette[start + usize::from(value(0, index))]),
            _ => [value(0, index); 3],
        };
        let alpha: u8 = if has_alpha { value(colors, index) } else { 255 };
        bytes.extend(color.map(|color| without_white(color, alpha)));
        bytes.push(alpha);
    }
    RgbaImage::from_raw(width as u32, height as u32, bytes).context("The document is damaged")
}

/// The flattened picture is laid on white even where it is transparent.
fn without_white(color: u8, alpha: u8) -> u8 {
    if alpha == 0 || alpha == 255 { return color; }
    let (color, alpha): (i32, i32) = (color.into(), alpha.into());
    ((color - (255 - alpha)) * 255 / alpha).clamp(0, 255) as u8
}

/// A negative number of layers tells that the first extra channel is the transparency.
fn has_merged_transparency(layers: &[u8], is_large: bool) -> bool {
    let mut reader: Reader<'_> = Reader(layers);
    let mut count = || -> Result<i16> {
        reader.number(if is_large { 8 } else { 4 })?;
        Ok(reader.short()? as i16)
    };
    count().is_ok_and(|count| count < 0)
}

fn read_planes(
    reader: &mut Reader<'_>,
    channels: usize,
    wanted: usize,
    row_length: usize,
    height: usize,
    is_large: bool,
) -> Result<Vec<Vec<u8>>> {
    match reader.short()? {
        0 => (0..wanted).map(|_| Ok(reader.take(row_length * height)?.to_vec())).collect(),
        1 => {
            let size: usize = if is_large { 4 } else { 2 };
            let lengths: &[u8] = reader.take(channels * height * size)?;
            let mut lengths: Reader<'_> = Reader(lengths);
            (0..wanted)
                .map(|_| {
                    let mut plane: Vec<u8> = Vec::with_capacity(row_length * height);
                    for row in 1..=height {
                        let length: usize = lengths.number(size)?;
                        unpack(reader.take(length)?, row * row_length, &mut plane);
                    }
                    Ok(plane)
                })
                .collect()
        }
        _ => bail!("The compression of this document cannot be read"),
    }
}

/// Appends a row compressed with PackBits, up to a length.
fn unpack(mut packed: &[u8], end: usize, plane: &mut Vec<u8>) {
    while plane.len() < end && let Some((&header, rest)) = packed.split_first() {
        let header: i8 = header as i8;
        if header >= 0 {
            let (copied, rest): (&[u8], &[u8]) = rest.split_at((header as usize + 1).min(rest.len()));
            plane.extend(copied);
            packed = rest;
        } else if header == i8::MIN {
            packed = rest;
        } else {
            let Some((&repeated, rest)) = rest.split_first() else { break };
            plane.extend(std::iter::repeat_n(repeated, (1 - isize::from(header)) as usize));
            packed = rest;
        }
    }
    plane.resize(end, 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn document(channels: u16, mode: u16, layers: &[u8], picture: &[u8]) -> Vec<u8> {
        let mut content: Vec<u8> = SIGNATURE.to_vec();
        content.extend([0, 1, 0, 0, 0, 0, 0, 0]);
        content.extend(channels.to_be_bytes());
        content.extend(1_u32.to_be_bytes());
        content.extend(2_u32.to_be_bytes());
        content.extend(8_u16.to_be_bytes());
        content.extend(mode.to_be_bytes());
        content.extend([0; 8]);
        content.extend((layers.len() as u32).to_be_bytes());
        content.extend(layers);
        content.extend(picture);
        content
    }

    #[test]
    fn reads_plain_and_packed_pictures() -> Result<()> {
        let image: RgbaImage = decode(&document(3, RGB, &[], &[0, 0, 1, 2, 3, 4, 5, 6]))?;
        assert_eq!([*image.get_pixel(0, 0), *image.get_pixel(1, 0)], [Rgba([1, 3, 5, 255]), Rgba([2, 4, 6, 255])]);
        let packed: [u8; 15] = [0, 1, 0, 2, 0, 3, 0, 2, 255, 9, 1, 7, 8, 255, 4];
        let image: RgbaImage = decode(&document(3, RGB, &[], &packed))?;
        assert_eq!([*image.get_pixel(0, 0), *image.get_pixel(1, 0)], [Rgba([9, 7, 4, 255]), Rgba([9, 8, 4, 255])]);
        Ok(())
    }

    #[test]
    fn transparency_is_told_by_the_layers() -> Result<()> {
        let picture: [u8; 10] = [0, 0, 255, 50, 255, 60, 255, 70, 0, 255];
        let layers: [u8; 6] = [0, 0, 0, 2, 255, 255];
        assert_eq!(*decode(&document(4, RGB, &layers, &picture))?.get_pixel(0, 0), Rgba([255, 255, 255, 0]));
        assert_eq!(*decode(&document(4, RGB, &[], &picture))?.get_pixel(0, 0), Rgba([255, 255, 255, 255]));
        Ok(())
    }

    #[test]
    fn damaged_documents_are_refused() {
        let content: Vec<u8> = document(3, RGB, &[], &[0, 0, 1, 2, 3]);
        assert!((0..=content.len()).all(|length| decode(&content[..length]).is_err() || length == content.len()));
        assert!(decode(&content).is_err());
    }
}
