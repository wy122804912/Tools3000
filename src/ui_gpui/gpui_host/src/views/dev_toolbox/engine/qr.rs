use image::{imageops, DynamicImage, GrayImage, Luma};
use qrcode::{bits::Bits, EcLevel, QrCode, Version};
use rqrr::{DeQRError, PreparedImage};

use super::{picture, Output, Request, ToolError};

pub(super) fn convert(request: &Request) -> Result<Output, ToolError> {
    if request.options.qr_generate {
        generate(&request.input)
    } else {
        recognize(&request.bytes)
    }
}

fn encode(text: &str) -> Result<QrCode, ToolError> {
    if text.is_empty() {
        return Err(ToolError::new("请输入二维码内容"));
    }
    // Even a version 40-L symbol fits at most 7089 digits. Avoid passing
    // unbounded text to the segment optimizer.
    if text.len() > 7089 {
        return Err(ToolError::new("二维码内容过长"));
    }
    for level in [EcLevel::M, EcLevel::L] {
        if text.is_ascii() {
            if let Ok(code) = QrCode::with_error_correction_level(text.as_bytes(), level) {
                return Ok(code);
            }
            continue;
        }
        // Declare UTF-8 explicitly. The automatic optimizer can otherwise
        // interpret some pairs of UTF-8 bytes as Shift JIS Kanji.
        for version in 1..=40 {
            let mut bits = Bits::new(Version::Normal(version));
            if bits.push_eci_designator(26).is_ok()
                && bits.push_byte_data(text.as_bytes()).is_ok()
                && bits.push_terminator(level).is_ok()
            {
                return QrCode::with_bits(bits, level)
                    .map_err(|_| ToolError::new("二维码内容过长"));
            }
        }
    }
    Err(ToolError::new("二维码内容过长"))
}

fn generate(text: &str) -> Result<Output, ToolError> {
    let code = encode(text)?;
    // Four quiet modules per side. Integer scaling keeps every edge sharp.
    // The largest possible square is (177 + 8) * 4 = 740 px, so preview()
    // encodes the PNG at its native size without any resampling.
    let side = code.width() as u32 + 8;
    let scale = 512u32.div_ceil(side).max(4);
    let image = code
        .render::<Luma<u8>>()
        .quiet_zone(true)
        .module_dimensions(scale, scale)
        .build();
    let (width, height) = image.dimensions();
    let png = picture::preview(DynamicImage::ImageLuma8(image))?;
    Ok(Output {
        image_bytes: png.clone(),
        preview_png: png,
        width,
        height,
        format: "png".into(),
        ..Default::default()
    })
}

fn grayscale(image: &DynamicImage) -> GrayImage {
    if !image.color().has_alpha() {
        return image.to_luma8();
    }
    // Transparent pixels are often stored as black. Composite over white
    // before thresholding so black-on-transparent codes remain readable.
    let pixels = image.to_luma_alpha8();
    GrayImage::from_fn(image.width(), image.height(), |x, y| {
        let [luma, alpha] = pixels.get_pixel(x, y).0;
        Luma([255 - ((255 - u16::from(luma)) * u16::from(alpha) / 255) as u8])
    })
}

fn recognize(bytes: &[u8]) -> Result<Output, ToolError> {
    let (image, format) = picture::load(bytes)?;
    let (width, height) = (image.width(), image.height());
    let mut gray = grayscale(&image);
    let preview_png = picture::preview(image)?;
    let mut found = Vec::new();
    let mut invalid_utf8 = false;
    // A single screenshot may contain both dark-on-light and light-on-dark
    // codes. Always try both polarities, then return matches in visual order.
    let mut scan = |pixels: GrayImage| {
        let mut prepared = PreparedImage::prepare(pixels);
        for grid in prepared.detect_grids() {
            match grid.decode() {
                Ok((_, text)) => {
                    let y = grid.bounds.iter().map(|p| p.y).min().unwrap_or_default();
                    let x = grid.bounds.iter().map(|p| p.x).min().unwrap_or_default();
                    found.push((y, x, text));
                }
                Err(DeQRError::EncodingError) => invalid_utf8 = true,
                Err(_) => {}
            }
        }
    };
    scan(gray.clone());
    imageops::invert(&mut gray);
    scan(gray);
    if found.is_empty() {
        return Err(ToolError::new(if invalid_utf8 {
            "二维码内容不是有效的 UTF-8 文本"
        } else {
            "未识别到二维码"
        }));
    }
    found.sort_by_key(|(y, x, _)| (*y, *x));
    let lines: Vec<_> = found.into_iter().map(|(_, _, text)| text).collect();
    Ok(Output {
        output: lines.join("\n"),
        image_bytes: bytes.to_vec(),
        preview_png,
        width,
        height,
        format: format.to_owned(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_round_trip_preserves_whitespace_and_quiet_zone() {
        let mut request = Request::default();
        request.options.qr_generate = true;
        request.input = "  开发工具箱 🦀\nhttps://example.org/a?x=1&y=2  ".to_owned();
        let generated = convert(&request).unwrap();
        assert_eq!(generated.format, "png");
        assert_eq!(generated.image_bytes, generated.preview_png);
        assert_eq!(generated.width, generated.height);
        assert!(generated.width >= 512);
        let (image, _) = picture::load(&generated.image_bytes).unwrap();
        let gray = image.into_luma8();
        assert_eq!(gray.dimensions(), (generated.width, generated.height));
        assert!(gray.rows().next().unwrap().all(|p| p.0 == [255]));

        request.options.qr_generate = false;
        request.bytes = generated.image_bytes;
        let decoded = convert(&request).unwrap();
        assert_eq!(decoded.output, request.input);
        assert_eq!(decoded.image_bytes, request.bytes);
    }

    #[test]
    fn mixed_polarity_codes_are_read_in_visual_order() {
        let square = |text: &str| {
            let png = generate(text).unwrap().image_bytes;
            picture::load(&png).unwrap().0.into_luma8()
        };
        let mut top = square("FIRST");
        imageops::invert(&mut top);
        let bottom = square("SECOND");
        let mut page = GrayImage::from_pixel(350, 700, Luma([255]));
        // Scale both codes by the same integer divisor for this fixture.
        for (image, y) in [(&top, 0), (&bottom, 350)] {
            let small = imageops::resize(
                image,
                image.width() / 2,
                image.height() / 2,
                imageops::FilterType::Nearest,
            );
            imageops::replace(&mut page, &small, 30, y);
        }
        let png = picture::preview(DynamicImage::ImageLuma8(page)).unwrap();
        assert_eq!(recognize(&png).unwrap().output, "FIRST\nSECOND");
    }

    #[test]
    fn invalid_input_is_reported_without_lossy_decoding() {
        assert_eq!(generate("").err().unwrap().message, "请输入二维码内容");
        assert_eq!(
            generate(&"x".repeat(7090)).err().unwrap().message,
            "二维码内容过长"
        );
        assert!(recognize(&vec![0; super::super::MAX_INPUT_BYTES + 1]).is_err());
        let empty = picture::preview(DynamicImage::new_luma8(64, 64)).unwrap();
        assert_eq!(recognize(&empty).err().unwrap().message, "未识别到二维码");

        let binary = QrCode::new([0xff, 0xfe])
            .unwrap()
            .render::<Luma<u8>>()
            .min_dimensions(400, 400)
            .build();
        let png = picture::preview(DynamicImage::ImageLuma8(binary)).unwrap();
        assert_eq!(
            recognize(&png).err().unwrap().message,
            "二维码内容不是有效的 UTF-8 文本"
        );
    }
}
