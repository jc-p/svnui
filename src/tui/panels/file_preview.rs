//! 组件预览结果到 svnui 既有接口的适配；文案、解码与终端展示归宿主。
use image::DynamicImage;
use std::{io, path::Path};
use tui_components::preview::{self, ImageError, PreviewContent, UnavailableReason};

pub const MAX_BYTES: u64 = preview::DEFAULT_MAX_BYTES;
pub enum FileContent {
    Text(String),
    Document(String),
    Image { pixels: DynamicImage, bytes: u64 },
    Disabled(String),
}
pub fn load(path: &Path) -> io::Result<FileContent> {
    let result = preview::load(path)?;
    let bytes = result.observed_bytes;
    Ok(match result.content {
        PreviewContent::Text(raw) => FileContent::Text(crate::text::decode_display(&raw, false)),
        PreviewContent::Document(document) => {
            // 字符截断原本已带提示；行列裁剪以前静默，现在也明确显示读取范围。
            let mut text = document.text;
            if document.truncation.rows || document.truncation.columns {
                text.push_str(&format!(
                    "\n… 表格范围受限 · 每表最多 {} 行 / {} 列",
                    preview::DEFAULT_MAX_DOCUMENT_ROWS,
                    preview::DEFAULT_MAX_DOCUMENT_COLS
                ));
            }
            FileContent::Document(text)
        }
        PreviewContent::Image(pixels) => FileContent::Image { pixels, bytes },
        PreviewContent::Unavailable(reason) => FileContent::Disabled(match reason {
            UnavailableReason::NotRegularFile => "此路径不是普通文件".into(),
            UnavailableReason::TooLarge { .. } => {
                format!("大文件预览已关闭 · {bytes} 字节 · 上限 2 MiB")
            }
            UnavailableReason::Archive => format!("压缩包预览已关闭 · {bytes} 字节"),
            UnavailableReason::Binary => format!("二进制文件 · {bytes} 字节 · 不支持内容预览"),
            UnavailableReason::Image(error) => {
                let reason = match error {
                    ImageError::Unrecognized => "图片格式无法识别或文件已损坏".into(),
                    ImageError::Unsupported => "暂不支持此图片格式".into(),
                    ImageError::Decode(reason) => reason,
                };
                format!("无法预览图片：{reason}")
            }
            UnavailableReason::ImageFeatureDisabled => "此构建未启用图片预览".into(),
            UnavailableReason::DocumentsFeatureDisabled => {
                "此构建未启用办公文档预览（docs feature）".into()
            }
            UnavailableReason::Document => "无法解析该文档：格式不受支持或文件已损坏".into(),
        }),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat;
    use std::{fs::File, io::Cursor};

    fn disabled(path: &Path) -> String {
        match load(path).unwrap() {
            FileContent::Disabled(reason) => reason,
            _ => panic!("应阻止预览：{}", path.display()),
        }
    }

    #[test]
    fn large_files_are_blocked_before_text_image_or_document_parsing() {
        let tmp = tempfile::tempdir().unwrap();
        for ext in ["txt", "png", "docx", "xlsx", "zip"] {
            let path = tmp.path().join(format!("large.{ext}"));
            File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
            assert!(disabled(&path).contains("大文件预览已关闭"));
        }
        let path = tmp.path().join("boundary.txt");
        std::fs::write(&path, vec![b'a'; MAX_BYTES as usize]).unwrap();
        assert!(
            matches!(load(&path).unwrap(), FileContent::Text(text) if text.len() as u64 == MAX_BYTES)
        );
    }

    #[test]
    fn archives_are_blocked_by_extension_or_signature() {
        let tmp = tempfile::tempdir().unwrap();
        for ext in ["zip", "tar", "gz", "rar", "7z", "xz", "zst", "JAR"] {
            let path = tmp.path().join(format!("archive.{ext}"));
            std::fs::write(&path, b"not parsed").unwrap();
            assert!(disabled(&path).contains("压缩包预览已关闭"));
        }
        for prefix in [
            b"PK\x03\x04".as_slice(),
            b"\x1f\x8b",
            b"Rar!",
            b"7z\xbc\xaf\x27\x1c",
            b"BZh",
            b"\xfd7zXZ\0",
            b"\x28\xb5\x2f\xfd",
        ] {
            for ext in ["txt", "csv"] {
                let path = tmp.path().join(format!("renamed.{ext}"));
                std::fs::write(&path, prefix).unwrap();
                assert!(disabled(&path).contains("压缩包预览已关闭"));
            }
        }
    }

    #[test]
    fn common_images_decode_by_content_and_invalid_images_have_a_notice() {
        let tmp = tempfile::tempdir().unwrap();
        let pixels =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([220, 30, 50])));
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
            ImageFormat::Bmp,
            ImageFormat::Ico,
        ] {
            let mut buffer = Cursor::new(Vec::new());
            let encoded_pixels = if format == ImageFormat::Ico {
                DynamicImage::ImageRgba8(pixels.to_rgba8())
            } else {
                pixels.clone()
            };
            encoded_pixels.write_to(&mut buffer, format).unwrap();
            let path = tmp.path().join("image-without-extension");
            std::fs::write(&path, buffer.into_inner()).unwrap();
            match load(&path).unwrap() {
                FileContent::Image { pixels, .. } => {
                    assert_eq!((pixels.width(), pixels.height()), (8, 8))
                }
                FileContent::Disabled(reason) => panic!("图片格式未正确分流：{format:?}，{reason}"),
                _ => panic!("图片格式未正确分流：{format:?}"),
            }
        }
        let path = tmp.path().join("broken.png");
        std::fs::write(&path, b"broken image").unwrap();
        assert!(disabled(&path).contains("无法预览图片"));
        DynamicImage::new_rgb8(9000, 1).save(&path).unwrap();
        assert!(disabled(&path).contains("无法预览图片"));
    }

    #[test]
    fn common_text_and_document_previews_are_preserved() {
        let tmp = tempfile::tempdir().unwrap();
        for ext in ["rs", "js", "json", "md", "html", "svg", "txt"] {
            let path = tmp.path().join(format!("source.{ext}"));
            std::fs::write(&path, "文本内容\n").unwrap();
            assert!(
                matches!(load(&path).unwrap(), FileContent::Text(text) if text == "文本内容\n")
            );
        }
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "name,value\n样例,123\n").unwrap();
        #[cfg(feature = "docs")]
        assert!(
            matches!(load(&path).unwrap(), FileContent::Document(text) if text.contains("样例"))
        );
        #[cfg(not(feature = "docs"))]
        assert!(matches!(load(&path).unwrap(), FileContent::Text(text) if text.contains("样例")));
        let path = tmp.path().join("binary.bin");
        std::fs::write(&path, b"data\0binary").unwrap();
        assert!(disabled(&path).contains("二进制文件"));
    }

    #[test]
    fn gbk_sql_preview_displays_chinese_without_changing_source_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("script.sql");
        let gbk = b"-- \xD6\xD0\xCE\xC4\nselect 1;\n";
        std::fs::write(&path, gbk).unwrap();
        match load(&path).unwrap() {
            FileContent::Text(text) => assert_eq!(text, "-- 中文\nselect 1;\n"),
            _ => panic!("GBK SQL 应显示为文本"),
        }
        assert_eq!(std::fs::read(&path).unwrap(), gbk);
    }
    #[cfg(feature = "docs")]
    #[test]
    fn document_clipping_notice_reports_rows_without_misreporting_chinese_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "x,y\n".repeat(2001)).unwrap();
        match load(&path).unwrap() {
            FileContent::Document(text) => assert!(text.contains("表格范围受限")),
            _ => panic!("应为文档"),
        }
        std::fs::write(&path, "中".repeat(100_000)).unwrap();
        match load(&path).unwrap() {
            FileContent::Document(text) => assert!(!text.contains("内容过长")),
            _ => panic!("应为文档"),
        }
    }
}
