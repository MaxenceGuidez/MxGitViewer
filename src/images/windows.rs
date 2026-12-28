//! Codecs of Windows, for the formats that come with the system or with an extension of the Microsoft Store.

use anyhow::{Context as _, Result};
use image::RgbaImage;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapDecoder, IWICBitmapFrameDecode, IWICFormatConverter,
    IWICImagingFactory, IWICStream, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};

/// COM on the current thread, for as long as this lives.
struct Com;

impl Com {
    fn start() -> Option<Self> {
        // fails on a thread that uses it another way, where it works all the same
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok().then_some(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub fn decode(content: &[u8]) -> Result<RgbaImage> {
    // dropped after everything it made
    let _com: Option<Com> = Com::start();
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream: IWICStream = factory.CreateStream()?;
        stream.InitializeFromMemory(content)?;
        let decoder: IWICBitmapDecoder =
            factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame: IWICBitmapFrameDecode = decoder.GetFrame(0)?;
        let converter: IWICFormatConverter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut width, mut height): (u32, u32) = (0, 0);
        converter.GetSize(&mut width, &mut height)?;
        let stride: u32 = width.checked_mul(4).context("The image is too large")?;
        // the size of a buffer is a 32-bit number for Windows
        let length: u32 = stride.checked_mul(height).context("The image is too large")?;
        let mut pixels: Vec<u8> = vec![0; length as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
        RgbaImage::from_raw(width, height, pixels).context("The image is incomplete")
    }
}
