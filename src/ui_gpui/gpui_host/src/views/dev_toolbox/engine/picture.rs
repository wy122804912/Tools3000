use std::{borrow::Cow, io::Cursor};

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use super::{codec, Output, Request, ToolError, MAX_BASE64_BYTES, MAX_INPUT_BYTES};

pub fn mime(format: &str) -> &'static str {
    match format {
        "png" => "image/png",
        "jpeg" | "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "tiff" | "tif" => "image/tiff",
        _ => "application/octet-stream",
    }
}

fn decode(input: &str) -> Result<Vec<u8>, ToolError> {
    let data = input.trim_start();
    let mut start = input.len() - data.len();
    if data
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
    {
        let header = data
            .split_once(',')
            .map(|(h, _)| h)
            .filter(|h| {
                h.len() <= 512
                    && h.rsplit(';')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case("base64"))
            })
            .ok_or_else(|| ToolError::at(input, start, "Expected a Base64 data URI"))?;
        start += header.len() + 1;
    }
    if input[start..].trim_end().len() > MAX_BASE64_BYTES {
        return Err(ToolError::new(
            "Encoded image exceeds the Base64 length limit",
        ));
    }
    codec::decode_base64(input, start)
}

pub(super) fn convert(request: &Request) -> Result<Output, ToolError> {
    let encoding = request.options.image_encode;
    let bytes = if encoding {
        Cow::Borrowed(&request.bytes[..])
    } else {
        Cow::Owned(decode(&request.input)?)
    };
    let (image, format) = load(&bytes)?;
    let (width, height) = (image.width(), image.height());
    Ok(Output {
        output: if encoding {
            STANDARD.encode(&bytes)
        } else {
            String::new()
        },
        image_bytes: bytes.into_owned(),
        preview_png: preview(image)?,
        width,
        height,
        format: format.to_owned(),
        ..Default::default()
    })
}

pub(super) fn load(bytes: &[u8]) -> Result<(DynamicImage, &'static str), ToolError> {
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(ToolError::new("Image exceeds 10 MiB"));
    }
    let kind = image::guess_format(bytes).map_err(|_| ToolError::new("Unrecognized image data"))?;
    let format = match kind {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::Gif => "gif",
        ImageFormat::WebP => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Ico => "ico",
        ImageFormat::Tiff => "tiff",
        _ => return Err(ToolError::new("Unsupported image format")),
    };

    // Decode just the first frame for display. Export and history keep the original bytes.
    let mut reader = ImageReader::with_format(Cursor::new(bytes), kind);
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let invalid = |_| ToolError::new("Invalid image or image exceeds decoder limits");
    let decoder = reader.into_decoder().map_err(invalid)?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > 32_000_000
        || decoder.total_bytes() > 128 * 1024 * 1024
    {
        return Err(ToolError::new("Image dimensions exceed preview limits"));
    }
    let image = DynamicImage::from_decoder(decoder).map_err(invalid)?;
    Ok((image, format))
}

pub(super) fn preview(image: DynamicImage) -> Result<Vec<u8>, ToolError> {
    let (width, height) = (image.width(), image.height());
    let small = if width > 768 || height > 768 {
        image.thumbnail(768, 768)
    } else {
        image
    };
    let mut preview = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(small.into_rgba8())
        .write_to(&mut preview, ImageFormat::Png)
        .map_err(|_| ToolError::new("Cannot generate image preview"))?;
    Ok(preview.into_inner())
}

#[cfg(test)]
mod tests {
    use super::super::{Options, Tool};
    use super::*;

    #[test]
    fn seven_formats_preserve_original_bytes_and_generate_png_preview() {
        for kind in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
            ImageFormat::Bmp,
            ImageFormat::Ico,
            ImageFormat::Tiff,
        ] {
            let mut original = Cursor::new(Vec::new());
            let image = if kind == ImageFormat::Ico {
                // ICO requires embedded PNG frames to be RGBA.
                DynamicImage::new_rgba8(8, 8)
            } else {
                DynamicImage::new_rgb8(8, 8)
            };
            image.write_to(&mut original, kind).unwrap();
            let mut request = Request {
                bytes: original.into_inner(),
                options: Options {
                    tool: Tool::Image,
                    ..Default::default()
                },
                ..Default::default()
            };
            let encoded = convert(&request).unwrap_or_else(|err| panic!("{kind:?}: {err:?}"));
            assert_eq!(encoded.image_bytes, request.bytes);
            assert_eq!(
                image::guess_format(&encoded.preview_png).unwrap(),
                ImageFormat::Png
            );
            assert_eq!((encoded.width, encoded.height), (8, 8));
            request.options.image_encode = false;
            for input in [
                encoded.output.clone(),
                format!("data:{};base64,{}", encoded.mime(), encoded.output),
            ] {
                request.input = input;
                let decoded = convert(&request).unwrap();
                assert_eq!(decoded.image_bytes, request.bytes);
                assert_eq!(decoded.format, encoded.format);
            }
        }
    }

    #[test]
    fn corrupt_oversized_and_non_images_fail_cleanly() {
        let mut request = Request {
            bytes: vec![0; MAX_INPUT_BYTES + 1],
            ..Default::default()
        };
        assert!(convert(&request).is_err());
        request.options.image_encode = false;
        for invalid in ["data:image/png,aabb", "", "YWJj", "iVBORw0KGgo=", "!"] {
            request.input = invalid.to_owned();
            assert!(convert(&request).is_err());
        }
    }
}
