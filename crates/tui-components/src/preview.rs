//! 有界文件快照与类型分流；文本解码、终端协议和业务文案由宿主决定。
//!
//! `filesystem` 仅依赖标准库，`image`、`documents` 分别启用可选解析器。
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(feature = "documents")]
mod document;
#[cfg(feature = "image")]
mod image;

pub const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_DOCUMENT_CHARS: usize = 200_000;
pub const DEFAULT_MAX_DOCUMENT_ROWS: usize = 2000;
pub const DEFAULT_MAX_DOCUMENT_COLS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewLimits {
    pub max_bytes: u64,
}
impl Default for PreviewLimits {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

/// 限制是否实际裁掉内容，不把已达到上限但没有多余内容标记为截断。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentTruncation {
    pub rows: bool,
    pub columns: bool,
    pub characters: bool,
}
impl DocumentTruncation {
    pub fn is_truncated(self) -> bool {
        self.rows || self.columns || self.characters
    }
}
#[derive(Debug)]
pub struct DocumentText {
    pub text: String,
    pub truncation: DocumentTruncation,
}
#[derive(Debug)]
pub enum ImageError {
    Unrecognized,
    Unsupported,
    Decode(String),
}
#[derive(Debug)]
pub enum UnavailableReason {
    NotRegularFile,
    TooLarge { limit: u64 },
    Archive,
    Binary,
    ImageFeatureDisabled,
    Image(ImageError),
    DocumentsFeatureDisabled,
    Document,
}
#[derive(Debug)]
pub enum PreviewContent {
    /// 保留原始字节，包括 BOM；编码策略由宿主复用已有解码器。
    Text(Vec<u8>),
    Document(DocumentText),
    #[cfg(feature = "image")]
    Image(::image::DynamicImage),
    Unavailable(UnavailableReason),
}
#[derive(Debug)]
pub struct FilePreview {
    pub source: PathBuf,
    /// 已读取或从元数据观察到的字节数；增长超限时仅为下界，不冒充最终文件大小。
    pub observed_bytes: u64,
    pub content: PreviewContent,
}

pub fn load(path: &Path) -> io::Result<FilePreview> {
    load_with_limits(path, PreviewLimits::default())
}
pub fn load_with_limits(path: &Path, limits: PreviewLimits) -> io::Result<FilePreview> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Ok(unavailable(
            path,
            metadata.len(),
            UnavailableReason::NotRegularFile,
        ));
    }
    if metadata.len() > limits.max_bytes {
        return Ok(unavailable(
            path,
            metadata.len(),
            UnavailableReason::TooLarge {
                limit: limits.max_bytes,
            },
        ));
    }
    if is_archive_extension(&extension(path)) {
        return Ok(unavailable(
            path,
            metadata.len(),
            UnavailableReason::Archive,
        ));
    }
    let file = File::open(path)?;
    // 打开后的句柄也须为普通文件，后续所有解析都使用这次有界读取的快照。
    let opened = file.metadata()?;
    if !opened.is_file() {
        return Ok(unavailable(
            path,
            opened.len(),
            UnavailableReason::NotRegularFile,
        ));
    }
    let bytes = read_bounded(file, limits.max_bytes)?;
    Ok(from_bytes(path, bytes, limits))
}

/// 为已经取得内容的宿主提供同一套分流；不再次读取路径。
pub fn from_bytes(path: &Path, bytes: Vec<u8>, limits: PreviewLimits) -> FilePreview {
    let observed_bytes = bytes.len() as u64;
    let ext = extension(path);
    let content = if observed_bytes > limits.max_bytes {
        PreviewContent::Unavailable(UnavailableReason::TooLarge {
            limit: limits.max_bytes,
        })
    } else if is_archive_extension(&ext) {
        PreviewContent::Unavailable(UnavailableReason::Archive)
    } else {
        classify(bytes, &ext)
    };
    FilePreview {
        source: path.to_owned(),
        observed_bytes,
        content,
    }
}

fn read_bounded(reader: impl Read, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    // 多读一字节判定读取期间增长，拒绝整份载入增长后的文件。
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}
fn unavailable(path: &Path, bytes: u64, reason: UnavailableReason) -> FilePreview {
    FilePreview {
        source: path.to_owned(),
        observed_bytes: bytes,
        content: PreviewContent::Unavailable(reason),
    }
}
fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
fn classify(bytes: Vec<u8>, ext: &str) -> PreviewContent {
    #[cfg(feature = "image")]
    let format = ::image::guess_format(&bytes).ok();
    #[cfg(feature = "image")]
    let image_candidate = format.is_some() || is_image_extension(ext);
    #[cfg(not(feature = "image"))]
    let image_candidate = has_image_signature(&bytes) || is_image_extension(ext);
    if image_candidate {
        #[cfg(feature = "image")]
        return match image::decode(&bytes, format) {
            Ok(pixels) => PreviewContent::Image(pixels),
            Err(reason) => PreviewContent::Unavailable(UnavailableReason::Image(reason)),
        };
        #[cfg(not(feature = "image"))]
        return PreviewContent::Unavailable(UnavailableReason::ImageFeatureDisabled);
    }
    let office = is_office_extension(ext);
    if !office && is_archive_signature(&bytes) {
        return PreviewContent::Unavailable(UnavailableReason::Archive);
    }
    if !office && bytes[..bytes.len().min(8192)].contains(&0) {
        return PreviewContent::Unavailable(UnavailableReason::Binary);
    }
    #[cfg(feature = "documents")]
    if office || matches!(ext, "csv" | "tsv") {
        return match document::extract(&bytes, ext) {
            Some(document) => PreviewContent::Document(document),
            None => PreviewContent::Unavailable(UnavailableReason::Document),
        };
    }
    #[cfg(not(feature = "documents"))]
    if office {
        return PreviewContent::Unavailable(UnavailableReason::DocumentsFeatureDisabled);
    }
    PreviewContent::Text(bytes)
}
fn is_office_extension(ext: &str) -> bool {
    matches!(ext, "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" | "docx")
}
fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "jpe" | "webp" | "gif" | "bmp" | "ico"
    )
}
#[cfg(not(feature = "image"))]
fn has_image_signature(bytes: &[u8]) -> bool {
    [
        b"\x89PNG\r\n\x1a\n".as_slice(),
        b"\xff\xd8\xff",
        b"GIF87a",
        b"GIF89a",
        b"BM",
        b"\0\0\x01\0",
        b"II*\0",
        b"MM\0*",
        b"DDS ",
    ]
    .iter()
    .any(|magic| bytes.starts_with(magic))
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}
fn is_archive_extension(ext: &str) -> bool {
    matches!(
        ext,
        "zip"
            | "zipx"
            | "rar"
            | "7z"
            | "tar"
            | "gz"
            | "tgz"
            | "bz2"
            | "tbz2"
            | "xz"
            | "txz"
            | "zst"
            | "tzst"
            | "lz"
            | "lz4"
            | "cab"
            | "jar"
            | "war"
            | "ear"
            | "apk"
    )
}
fn is_archive_signature(bytes: &[u8]) -> bool {
    [
        b"PK\x03\x04".as_slice(),
        b"PK\x05\x06",
        b"PK\x07\x08",
        b"\x1f\x8b",
        b"Rar!",
        b"7z\xbc\xaf\x27\x1c",
        b"BZh",
        b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd",
        b"\x04\x22\x4d\x18",
    ]
    .iter()
    .any(|magic| bytes.starts_with(magic))
        || bytes.get(257..262) == Some(b"ustar".as_slice())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn growth_during_read_only_consumes_the_limit_and_one_probe_byte() {
        let mut source = io::Cursor::new(vec![b'a'; 100]);
        let bytes = read_bounded(&mut source, 8).unwrap();
        assert_eq!(bytes.len(), 9);
        assert_eq!(source.position(), 9);
        assert!(matches!(
            from_bytes(
                Path::new("growing.txt"),
                bytes,
                PreviewLimits { max_bytes: 8 }
            )
            .content,
            PreviewContent::Unavailable(UnavailableReason::TooLarge { limit: 8 })
        ));
    }
}
