//! A captured picture as a small JPEG, made by Windows' own encoder. A
//! screen is about a tenth of its PNG, which matters when it goes over the
//! network with every step.

use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapEncoder, BitmapInterpolationMode, BitmapPixelFormat,
};
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};

use crate::capture::Frame;
use crate::com::Mta;

/// `frame` as JPEG, its long side at most `longest` pixels.
pub fn jpeg(frame: &Frame, longest: u32) -> Result<Vec<u8>, String> {
    encode(frame, longest).map_err(|e| format!("the picture could not be made: {e}"))
}

fn encode(f: &Frame, longest: u32) -> windows::core::Result<Vec<u8>> {
    let _com = Mta::enter()?;
    let stream = InMemoryRandomAccessStream::new()?;
    let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::JpegEncoderId()?, &stream)?.join()?;
    encoder.SetPixelData(
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Ignore,
        f.width,
        f.height,
        96.0,
        96.0,
        &f.bgra,
    )?;
    let long = f.width.max(f.height);
    if long > longest {
        let part = |v: u32| (u64::from(v) * u64::from(longest) / u64::from(long)).max(1) as u32;
        let t = encoder.BitmapTransform()?;
        t.SetScaledWidth(part(f.width))?;
        t.SetScaledHeight(part(f.height))?;
        t.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    }
    encoder.FlushAsync()?.join()?;
    let size = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut out = vec![0u8; size as usize];
    reader.ReadBytes(&mut out)?;
    Ok(out)
}
