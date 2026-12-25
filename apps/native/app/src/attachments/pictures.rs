//! Decoding and encoding of images, always within limits and never on the UI thread.
use super::kinds::{MAX_IMAGE, MAX_IMAGE_SOURCE};
use gpui_kit::RenderImage;
use image::{
    DynamicImage, Frame, ImageDecoder as _, ImageEncoder as _, ImageFormat, ImageReader, Limits,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    imageops::FilterType,
};
use std::{
    io::Cursor,
    sync::{Arc, Mutex},
};

/// Providers refuse larger ones once a request holds many images.
const MAX_EDGE: u32 = 2000;
/// A small file can claim a huge canvas. This is the largest phone photo, with some room.
const MAX_PIXELS: u64 = 128_000_000;
const MAX_DECODER_MEMORY: u64 = 640 * 1024 * 1024;
const TILE: u32 = 192;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refusal {
    Unreadable,
    TooLarge,
}

impl Refusal {
    pub fn text(self, name: &str) -> String {
        match self {
            Refusal::Unreadable => format!("'{name}' could not be read as an image."),
            Refusal::TooLarge => format!("'{name}' is too large to attach, even after compression."),
        }
    }
}

struct Decoded {
    image: DynamicImage,
    format: ImageFormat,
    profile: Option<Vec<u8>>,
}

/// One at a time: each may need hundreds of megabytes.
static TURN: Mutex<()> = Mutex::new(());

fn decode(bytes: &[u8]) -> Result<Decoded, Refusal> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| Refusal::Unreadable)?;
    let format = reader.format().filter(|format| matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Ico | ImageFormat::Tiff)).ok_or(Refusal::Unreadable)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODER_MEMORY);
    reader.limits(limits);
    let refuse = |error| if matches!(error, image::ImageError::Limits(_)) { Refusal::TooLarge } else { Refusal::Unreadable };
    let mut decoder = reader.into_decoder().map_err(refuse)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS || decoder.total_bytes() > MAX_DECODER_MEMORY {
        return Err(Refusal::TooLarge);
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let profile = decoder.icc_profile().ok().flatten();
    let mut image = DynamicImage::from_decoder(decoder).map_err(refuse)?;
    image.apply_orientation(orientation);
    Ok(Decoded { image, format, profile })
}

pub struct Prepared {
    pub bytes: Vec<u8>,
    pub name: String,
    pub mime: &'static str,
    pub tile: Arc<RenderImage>,
}

fn mime(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

/// Checks that an image can be read and makes it fit for sending. Its type is the one its bytes
/// show: providers refuse an image that disagrees with its declared type.
pub fn prepare(bytes: Vec<u8>, name: &str) -> Result<Prepared, Refusal> {
    if bytes.len() as u64 > MAX_IMAGE_SOURCE {
        return Err(Refusal::TooLarge);
    }
    let _turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    let decoded = decode(&bytes)?;
    let tile = tile(&decoded.image);
    let fits = decoded.image.width().max(decoded.image.height()) <= MAX_EDGE;
    let kept = match mime(decoded.format) {
        Some(mime) if fits || matches!(decoded.format, ImageFormat::Gif | ImageFormat::WebP) => Some((bytes, mime)),
        Some(mime) => Some((encode(&fit(&decoded.image, MAX_EDGE), decoded.format, &decoded.profile, 92).ok_or(Refusal::Unreadable)?, mime)),
        // A screenshot from the Windows clipboard, for one.
        None => encode(&fit(&decoded.image, MAX_EDGE), ImageFormat::Png, &decoded.profile, 92).map(|bytes| (bytes, "image/png")),
    };
    if let Some((bytes, mime)) = kept.filter(|(bytes, _)| bytes.len() as u64 <= MAX_IMAGE) {
        return Ok(Prepared { bytes, name: name.into(), mime, tile });
    }
    for scale in [1., 0.75, 0.55] {
        let edge = MAX_EDGE.min(decoded.image.width().max(decoded.image.height()));
        let image = matte(&fit(&decoded.image, (edge as f32 * scale) as u32));
        for quality in [92, 85, 78, 68] {
            let bytes = encode(&image, ImageFormat::Jpeg, &decoded.profile, quality).ok_or(Refusal::Unreadable)?;
            if bytes.len() as u64 <= MAX_IMAGE {
                let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
                return Ok(Prepared { bytes, name: format!("{stem}.jpg"), mime: "image/jpeg", tile });
            }
        }
    }
    Err(Refusal::TooLarge)
}

fn fit(image: &DynamicImage, edge: u32) -> DynamicImage {
    if image.width().max(image.height()) <= edge { image.clone() } else { image.resize(edge, edge, FilterType::CatmullRom) }
}

/// JPEG has no transparency; white stands in for it, as in the web app.
fn matte(image: &DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return image.clone();
    }
    let mut pixels = image.to_rgba8();
    for pixel in pixels.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = ((u32::from(pixel[channel]) * alpha + 255 * (255 - alpha)) / 255) as u8;
        }
    }
    DynamicImage::ImageRgba8(pixels).into_rgb8().into()
}

fn encode(image: &DynamicImage, format: ImageFormat, profile: &Option<Vec<u8>>, quality: u8) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if format == ImageFormat::Jpeg {
        let image = DynamicImage::ImageRgb8(image.to_rgb8());
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
        if let Some(profile) = profile {
            let _ = encoder.set_icc_profile(profile.clone());
        }
        image.write_with_encoder(encoder).ok()?;
    } else {
        let mut encoder = PngEncoder::new(&mut bytes);
        if let Some(profile) = profile {
            let _ = encoder.set_icc_profile(profile.clone());
        }
        image.write_with_encoder(encoder).ok()?;
    }
    Some(bytes)
}

fn render(image: DynamicImage) -> Arc<RenderImage> {
    let mut pixels = image.into_rgba8();
    pixels.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Arc::new(RenderImage::new(vec![Frame::new(pixels)]))
}

/// The middle of the image as a square.
fn tile(image: &DynamicImage) -> Arc<RenderImage> {
    let side = image.width().min(image.height());
    let square = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side);
    render(if side > TILE { square.thumbnail_exact(TILE, TILE) } else { square })
}

pub fn square(bytes: &[u8]) -> Result<Arc<RenderImage>, Refusal> {
    let _turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    Ok(tile(&decode(bytes)?.image))
}

/// The whole image, at most `edge` pixels on a side.
pub fn shown(bytes: &[u8], edge: u32) -> Result<Arc<RenderImage>, Refusal> {
    let _turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    Ok(render(fit(&decode(bytes)?.image, edge)))
}

/// Any supported image as the one format every other app can paste.
#[cfg(not(target_os = "linux"))]
pub fn png(bytes: &[u8]) -> Result<Vec<u8>, Refusal> {
    let _turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    let decoded = decode(bytes)?;
    if decoded.format == ImageFormat::Png {
        return Ok(bytes.to_vec());
    }
    encode(&decoded.image, ImageFormat::Png, &decoded.profile, 92).ok_or(Refusal::Unreadable)
}

#[cfg(target_os = "linux")]
pub fn pixels(bytes: &[u8]) -> Result<image::RgbaImage, Refusal> {
    let _turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    Ok(decode(bytes)?.image.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        encode(&DynamicImage::new_rgba8(width, height), ImageFormat::Png, &None, 92).unwrap()
    }

    /// A PNG of a few bytes that claims `side` × `side` pixels.
    fn bomb(side: u32) -> Vec<u8> {
        let mut bytes = png(1, 1);
        bytes[16..20].copy_from_slice(&side.to_be_bytes());
        bytes[20..24].copy_from_slice(&side.to_be_bytes());
        let mut crc = u32::MAX;
        for byte in &bytes[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
        bytes
    }

    #[test]
    fn an_image_that_claims_too_much_is_refused_before_it_is_decoded() {
        assert_eq!(prepare(bomb(60_000), "a.png").err(), Some(Refusal::TooLarge));
        assert_eq!(prepare(b"\x89PNG\r\n\x1a\nnot really".to_vec(), "a.png").err(), Some(Refusal::Unreadable));
        let cut = png(300, 300);
        assert_eq!(prepare(cut[..cut.len() / 2].to_vec(), "a.png").err(), Some(Refusal::Unreadable));
    }

    #[test]
    fn an_image_goes_out_with_the_type_of_its_bytes_and_within_the_edge() {
        let small = png(30, 20);
        let kept = prepare(small.clone(), "a.jpg").unwrap();
        assert_eq!((kept.bytes, kept.mime), (small, "image/png"));
        let large = prepare(png(4000, 1000), "a.png").unwrap();
        let image = decode(&large.bytes).unwrap().image;
        assert_eq!((image.width(), image.height()), (2000, 500));
    }
}
