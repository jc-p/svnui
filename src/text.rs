//! 仅用于正文显示的编码兼容；不用于 XML、文件写入或提交参数。

use std::borrow::Cow;

/// UTF-8 优先，按行兼容 GBK/GB18030，避免混合编码 diff 中的路径和正文互相干扰。
pub(crate) fn decode_display(bytes: &[u8], truncated: bool) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    let mut text = String::with_capacity(bytes.len());
    let mut offset = 0;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        offset += line.len();
        text.push_str(&decode_line(line, truncated && offset == bytes.len()));
    }
    text
}

fn decode_line(bytes: &[u8], truncated: bool) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => return Cow::Borrowed(text),
        // 预览上限切断了 UTF-8 字符时，只丢弃不完整尾部。
        Err(error) if truncated && error.error_len().is_none() => {
            return String::from_utf8_lossy(&bytes[..error.valid_up_to()]);
        }
        Err(_) => {}
    }
    if let Some(text) =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)
    {
        return text;
    }
    // GB18030 字符最多四字节，截断时尝试去掉至多三个尾字节。
    if truncated {
        for tail in 1..=3.min(bytes.len()) {
            if let Some(text) = encoding_rs::GB18030
                .decode_without_bom_handling_and_without_replacement(&bytes[..bytes.len() - tail])
            {
                return text;
            }
        }
    }
    // 无法严格解码的行保留既有容错行为，不静默丢掉整行内容。
    String::from_utf8_lossy(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_ascii_bom_and_gbk_sql_are_readable() {
        for text in ["select 1;\n", "-- 中文\n", ""] {
            assert_eq!(decode_display(text.as_bytes(), false), text);
        }
        assert_eq!(decode_display(b"\xEF\xBB\xBFselect 1;", false), "select 1;");
        assert_eq!(decode_display(b"-- \xD6\xD0\xCE\xC4\n", false), "-- 中文\n");
        assert_eq!(
            decode_display(b"-- \x95\x32\x82\x36\x94\x39\xFC\x36\n", false),
            "-- 𠀀😀\n"
        );
    }

    #[test]
    fn diff_keeps_utf8_headers_and_independently_decodes_gbk_and_utf8_lines() {
        let mut bytes = "Index: 中文.sql\n--- 中文.sql\n+++ 中文.sql\n@@ -1 +1 @@\n"
            .as_bytes()
            .to_vec();
        bytes.extend_from_slice(b"--- \xD6\xD0\xCE\xC4\n");
        bytes.extend_from_slice("+-- UTF-8 中文\n".as_bytes());
        assert_eq!(
            decode_display(&bytes, false),
            "Index: 中文.sql\n--- 中文.sql\n+++ 中文.sql\n@@ -1 +1 @@\n--- 中文\n+-- UTF-8 中文\n"
        );
    }

    #[test]
    fn truncated_multibyte_tails_are_not_replacement_characters() {
        assert_eq!(decode_display(b"-- \xD6\xD0\xCE", true), "-- 中");
        assert_eq!(decode_display(b"-- \xE4\xB8\xAD\xE6", true), "-- 中");
        assert_eq!(decode_display(b"\xFF", false), "�");
    }
}
