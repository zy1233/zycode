//! The picture as it goes to the provider.
//!
//! A clip is 16:9, and the portrait shows the square in its middle. So the middle square of the
//! picture goes into the middle of a 16:9 canvas, and the provider has nothing to crop. The new
//! file also holds no metadata of the old one, such as the place where a photo was taken.

use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, Rgb, RgbImage};

use crate::ClipError;

pub(crate) const WIDTH: u32 = 1280;
pub(crate) const HEIGHT: u32 = 720;
const MAX_SIDE: u32 = 12_000;
/// Behind the transparent parts of a picture: a clip has none.
const PAPER: [u8; 3] = [0xF6, 0xF3, 0xEC];

fn decode(path: &Path) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // A photo of a phone is often stored on its side.
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// The JPEG that goes into the request.
pub(crate) fn prepare(path: &Path) -> Result<Vec<u8>, ClipError> {
    let failed = |e: image::ImageError| ClipError::new("picture", e.to_string());
    let picture = decode(path).map_err(failed)?;
    let side = picture.width().min(picture.height());
    let square = picture
        .crop_imm(
            (picture.width() - side) / 2,
            (picture.height() - side) / 2,
            side,
            side,
        )
        .resize_exact(HEIGHT, HEIGHT, FilterType::Lanczos3)
        .to_rgba8();

    let mut middle = RgbImage::new(HEIGHT, HEIGHT);
    for (x, y, pixel) in square.enumerate_pixels() {
        let [r, g, b, alpha] = pixel.0;
        let mix = |front: u8, back: u8| {
            let (front, back, alpha) = (u32::from(front), u32::from(back), u32::from(alpha));
            u8::try_from((front * alpha + back * (255 - alpha)) / 255).unwrap_or(u8::MAX)
        };
        let over = [mix(r, PAPER[0]), mix(g, PAPER[1]), mix(b, PAPER[2])];
        middle.put_pixel(x, y, Rgb(over));
    }
    // The sides go on with the colors of the edge. The portrait does not show them.
    let left = (WIDTH - HEIGHT) / 2;
    let canvas = RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
        *middle.get_pixel(x.saturating_sub(left).min(HEIGHT - 1), y)
    });

    let mut jpeg = Cursor::new(Vec::new());
    canvas
        .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, 92))
        .map_err(failed)?;
    Ok(jpeg.into_inner())
}
