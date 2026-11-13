//! 图片解码沿用宿主原有的格式与资源上限，不接管终端协议。
use super::ImageError;
use ::image::{DynamicImage, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

pub(super) fn decode(
    bytes: &[u8],
    format: Option<ImageFormat>,
) -> Result<DynamicImage, ImageError> {
    let format = format.ok_or(ImageError::Unrecognized)?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::WebP
            | ImageFormat::Gif
            | ImageFormat::Bmp
            | ImageFormat::Ico
    ) {
        return Err(ImageError::Unsupported);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    // 压缩后的图片很小也可能有巨大尺寸，限制解码内存及单边像素数。
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| ImageError::Decode(e.to_string()))
}
