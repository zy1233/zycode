//! Read the QR code of a pairing link from a photo.

use image::GrayImage;
use image::imageops::{FilterType, resize};
use rqrr::PreparedImage;

/// The longer side of the photo for each try, in pixels. A photo of a screen has a pattern of fine
/// lines, and a smaller picture has less of it.
const SIDES: [u32; 3] = [1_600, 1_000, 600];

/// The first pairing link in the photo. A QR code of something else is not one.
pub fn read(photo: &[u8]) -> Result<Option<String>, String> {
    let photo = image::load_from_memory(photo).map_err(|error| error.to_string())?;
    let photo = photo.into_luma8();
    Ok(SIDES
        .iter()
        .find_map(|side| link_in(&at_most(&photo, *side))))
}

fn at_most(photo: &GrayImage, side: u32) -> GrayImage {
    let (width, height) = photo.dimensions();
    let longer = width.max(height);
    if longer <= side {
        return photo.clone();
    }
    let scaled = |length: u32| (length * side / longer).max(1);
    resize(photo, scaled(width), scaled(height), FilterType::Triangle)
}

fn link_in(photo: &GrayImage) -> Option<String> {
    let (width, height) = photo.dimensions();
    let at = |x, y| photo.get_pixel(x as u32, y as u32).0[0];
    let mut photo = PreparedImage::prepare_from_greyscale(width as usize, height as usize, at);
    let codes = photo.detect_grids().into_iter();
    let mut texts = codes.filter_map(|code| Some(code.decode().ok()?.1));
    texts.find(|text| text.starts_with("zycode://"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Luma};
    use qrcodegen::{QrCode, QrCodeEcc};
    use std::io::Cursor;

    /// As long as a link with two addresses and a relay (280 bytes).
    fn link() -> String {
        format!("zycode://pair?v=1&k={}", "aB3-_xY9".repeat(33))
    }

    /// A photo as a hand takes it: the code is on a grey screen, turned by `degrees`, with fewer
    /// contrasts, not sharp, brighter on one side, and with noise.
    fn photo(text: &str, square: f32, degrees: f32) -> GrayImage {
        let code = QrCode::encode_text(text, QrCodeEcc::Medium).unwrap();
        let (width, height) = (1_536, 2_048);
        let (sin, cos) = degrees.to_radians().sin_cos();
        let side = code.size() as f32;
        let mut noise = 7_u32;
        let sharp = GrayImage::from_fn(width, height, |x, y| {
            let (x, y) = (x as f32 - 768.0, y as f32 - 1_024.0);
            let column = (x * cos + y * sin) / square + side / 2.0;
            let row = (y * cos - x * sin) / square + side / 2.0;
            let border = |at: f32| (-4.0..side + 4.0).contains(&at);
            let light = if !(border(column) && border(row)) {
                90.0
            } else if code.get_module(column.floor() as i32, row.floor() as i32) {
                55.0
            } else {
                200.0
            };
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let grain = (noise >> 16) % 24;
            Luma([(light + x / 40.0 + grain as f32) as u8])
        });
        image::imageops::blur(&sharp, 1.5)
    }

    fn jpeg(photo: &GrayImage) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        photo.write_to(&mut bytes, ImageFormat::Jpeg).unwrap();
        bytes.into_inner()
    }

    #[test]
    fn a_photo_of_the_code_gives_the_link() {
        for (square, degrees) in [(16.0, 0.0), (12.0, 7.0), (9.0, -20.0), (6.0, 95.0)] {
            let photo = jpeg(&photo(&link(), square, degrees));
            let read = read(&photo).unwrap();
            assert_eq!(read, Some(link()), "{square} pixels, {degrees} degrees");
        }
    }

    #[test]
    fn another_code_or_none_is_nothing() {
        let other = jpeg(&photo("https://example.com/zycode://pair", 16.0, 0.0));
        assert_eq!(read(&other).unwrap(), None);
        let empty = jpeg(&GrayImage::from_pixel(400, 300, Luma([128])));
        assert_eq!(read(&empty).unwrap(), None);
        assert!(read(b"not a photo").is_err());
    }
}
