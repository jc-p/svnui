//! 示例共用的展示适配；库只返回结构化结果，宿主决定解码和文案。
use std::{io, path::Path};
use tui_components::{
    preview::{self, PreviewContent, UnavailableReason},
    reader::{ReaderLimits, ReaderLine, TextReader},
};
pub struct PreparedPreview {
    pub reader: TextReader,
    pub summary: String,
    pub readable: bool,
}
impl PreparedPreview {
    pub fn title(&self, display_path: &Path) -> String {
        format!("{} · {}", display_path.display(), self.summary)
    }
}
pub fn prepare(path: &Path) -> io::Result<PreparedPreview> {
    let file = preview::load(path)?;
    let readable = matches!(
        &file.content,
        PreviewContent::Text(_) | PreviewContent::Document(_)
    );
    let (body, status) = match file.content {
        // 示例选择 UTF-8/BOM + 容错；svnui 使用自己的 GBK/GB18030 解码器。
        PreviewContent::Text(bytes) => (
            String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
                .into_owned(),
            "文本",
        ),
        PreviewContent::Document(document) => (
            document.text,
            if document.truncation.is_truncated() {
                "文档 · 范围受限"
            } else {
                "文档"
            },
        ),
        #[cfg(feature = "image")]
        PreviewContent::Image(pixels) => (
            format!(
                "图片已解码：{} × {} 像素\n终端图片协议由宿主选择；此示例展示解析结果。",
                pixels.width(),
                pixels.height()
            ),
            "图片",
        ),
        PreviewContent::Unavailable(reason) => (
            match reason {
                UnavailableReason::NotRegularFile => "此路径不是普通文件".into(),
                UnavailableReason::TooLarge { limit } => format!("文件超出读取上限 {limit} 字节"),
                UnavailableReason::Archive => "压缩包预览已关闭".into(),
                UnavailableReason::Binary => "二进制文件不支持文本预览".into(),
                UnavailableReason::ImageFeatureDisabled => "请启用 image feature 解析图片".into(),
                UnavailableReason::Image(reason) => format!("图片无法解析：{reason:?}"),
                UnavailableReason::DocumentsFeatureDisabled => {
                    "请启用 documents feature 解析办公文档".into()
                }
                UnavailableReason::Document => "文档无法解析".into(),
            },
            "提示",
        ),
    };
    let rows = body
        .lines()
        .take(5001)
        .map(|line| ReaderLine::new(line.to_owned().into()))
        .collect();
    let reader = TextReader::with_rows(
        rows,
        ReaderLimits {
            max_lines: 5000,
            ..ReaderLimits::default()
        },
    );
    let summary = format!(
        "{status} · {} 字节{}",
        file.observed_bytes,
        if reader.content_truncated() {
            " · 行数受限"
        } else {
            ""
        }
    );
    Ok(PreparedPreview {
        reader,
        summary,
        readable,
    })
}
