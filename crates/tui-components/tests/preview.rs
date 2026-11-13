#![cfg(feature = "filesystem")]
use std::{fs, path::Path};
use tui_components::preview::{self, PreviewContent, PreviewLimits, UnavailableReason};

fn snapshot(name: &str, bytes: Vec<u8>) -> preview::FilePreview {
    preview::from_bytes(Path::new(name), bytes, PreviewLimits::default())
}

#[test]
fn text_snapshot_preserves_bytes_bom_and_source_without_rereading_path() {
    for bytes in [
        b"\xef\xbb\xbfhello".to_vec(),
        "中文\n".as_bytes().to_vec(),
        b"-- \xd6\xd0\xce\xc4\n".to_vec(),
        b"-- \x95\x32\x82\x36\n".to_vec(),
        Vec::new(),
    ] {
        let file = snapshot("nonexistent-source.sql", bytes.clone());
        assert_eq!(file.source, Path::new("nonexistent-source.sql"));
        assert_eq!(file.observed_bytes, bytes.len() as u64);
        assert!(matches!(file.content, PreviewContent::Text(raw) if raw == bytes));
    }
}

#[test]
fn byte_budget_blocks_every_kind_before_parsing_and_accepts_exact_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    for ext in ["txt", "png", "docx", "xlsx", "zip"] {
        let path = tmp.path().join(format!("large.{ext}"));
        fs::File::create(&path)
            .unwrap()
            .set_len(preview::DEFAULT_MAX_BYTES + 1)
            .unwrap();
        let result = preview::load(&path).unwrap();
        assert_eq!(result.observed_bytes, preview::DEFAULT_MAX_BYTES + 1);
        assert!(
            matches!(result.content, PreviewContent::Unavailable(UnavailableReason::TooLarge { limit }) if limit == preview::DEFAULT_MAX_BYTES)
        );
    }
    let path = tmp.path().join("exact.txt");
    fs::write(&path, b"1234").unwrap();
    assert!(
        matches!(preview::load_with_limits(&path, PreviewLimits { max_bytes: 4 }).unwrap().content, PreviewContent::Text(raw) if raw == b"1234")
    );
    assert!(matches!(
        preview::load_with_limits(&path, PreviewLimits { max_bytes: 3 })
            .unwrap()
            .content,
        PreviewContent::Unavailable(UnavailableReason::TooLarge { limit: 3 })
    ));
    fs::write(&path, []).unwrap();
    assert!(
        matches!(preview::load_with_limits(&path, PreviewLimits { max_bytes: 0 }).unwrap().content, PreviewContent::Text(raw) if raw.is_empty())
    );
}

#[test]
fn missing_and_non_regular_paths_are_distinct_from_parse_failures() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(
        preview::load(&tmp.path().join("deleted.txt"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(matches!(
        preview::load(tmp.path()).unwrap().content,
        PreviewContent::Unavailable(UnavailableReason::NotRegularFile)
    ));
}

#[cfg(unix)]
#[test]
fn permission_failure_is_returned_as_io_error() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("private.txt");
    fs::write(&path, "private").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let result = preview::load(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
}

#[test]
fn archives_and_binary_inputs_are_structured_unavailable_results() {
    for extension in ["ZIP", "tar", "gz", "rar", "7z", "xz", "zst", "JAR"] {
        assert!(matches!(
            snapshot(&format!("a.{extension}"), b"not parsed".to_vec()).content,
            PreviewContent::Unavailable(UnavailableReason::Archive)
        ));
    }
    for prefix in [
        b"PK\x03\x04".as_slice(),
        b"\x1f\x8b",
        b"Rar!",
        b"7z\xbc\xaf\x27\x1c",
        b"BZh",
        b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd",
        b"\x04\x22\x4d\x18",
    ] {
        assert!(matches!(
            snapshot("renamed.txt", prefix.to_vec()).content,
            PreviewContent::Unavailable(UnavailableReason::Archive)
        ));
    }
    let mut tar = vec![b'a'; 262];
    tar[257..262].copy_from_slice(b"ustar");
    assert!(matches!(
        snapshot("a.txt", tar).content,
        PreviewContent::Unavailable(UnavailableReason::Archive)
    ));
    assert!(matches!(
        snapshot("a.bin", b"data\0data".to_vec()).content,
        PreviewContent::Unavailable(UnavailableReason::Binary)
    ));
}

#[cfg(not(feature = "image"))]
#[test]
fn images_without_decoder_report_disabled_instead_of_becoming_text() {
    for (name, bytes) in [
        ("a.png", b"broken".as_slice()),
        ("a.txt", b"\x89PNG\r\n\x1a\n"),
        ("a", b"GIF89a"),
    ] {
        assert!(matches!(
            snapshot(name, bytes.to_vec()).content,
            PreviewContent::Unavailable(UnavailableReason::ImageFeatureDisabled)
        ));
    }
}

#[cfg(not(feature = "documents"))]
#[test]
fn documents_without_parser_are_disabled_but_csv_remains_plain_text() {
    for extension in ["docx", "xls", "XLSX", "xlsm", "xlsb", "ods"] {
        assert!(matches!(
            snapshot(&format!("a.{extension}"), b"PK\x03\x04".to_vec()).content,
            PreviewContent::Unavailable(UnavailableReason::DocumentsFeatureDisabled)
        ));
    }
    assert!(matches!(
        snapshot("a.csv", b"name,value\nhello,42".to_vec()).content,
        PreviewContent::Text(_)
    ));
}

#[cfg(feature = "image")]
#[test]
fn images_decode_by_content_with_format_dimension_and_memory_guards() {
    use image::{DynamicImage, ImageFormat};
    use std::io::Cursor;
    for format in [
        ImageFormat::Png,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
        ImageFormat::Gif,
        ImageFormat::Bmp,
        ImageFormat::Ico,
    ] {
        let pixels = if format == ImageFormat::Ico {
            DynamicImage::new_rgba8(8, 8)
        } else {
            DynamicImage::new_rgb8(8, 8)
        };
        let mut output = Cursor::new(Vec::new());
        pixels.write_to(&mut output, format).unwrap();
        let result = snapshot("no-extension", output.into_inner());
        assert!(
            matches!(result.content, PreviewContent::Image(pixels) if pixels.width() == 8 && pixels.height() == 8)
        );
    }
    assert!(matches!(
        snapshot("broken.png", b"broken".to_vec()).content,
        PreviewContent::Unavailable(UnavailableReason::Image(preview::ImageError::Unrecognized))
    ));
    let mut output = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(9000, 1)
        .write_to(&mut output, ImageFormat::Png)
        .unwrap();
    assert!(matches!(
        snapshot("large.png", output.into_inner()).content,
        PreviewContent::Unavailable(UnavailableReason::Image(preview::ImageError::Decode(_)))
    ));
}

#[cfg(feature = "documents")]
#[test]
fn real_office_snapshots_extract_without_reopening_source() {
    for (name, bytes, expected) in [
        (
            "deleted.docx",
            include_bytes!("fixtures/tiny.docx").as_slice(),
            "中文 document",
        ),
        (
            "deleted.xlsx",
            include_bytes!("fixtures/tiny.xlsx").as_slice(),
            "中文",
        ),
        (
            "table.csv",
            "name,value\n\"中文,值\",42\n".as_bytes(),
            "中文,值",
        ),
        ("table.tsv", "name\tvalue\n中文\t42\n".as_bytes(), "中文"),
    ] {
        let result = snapshot(name, bytes.to_vec());
        match result.content {
            PreviewContent::Document(document) => {
                assert!(document.text.contains(expected), "{}", document.text);
                assert!(!document.truncation.is_truncated());
            }
            other => panic!("{name}: {other:?}"),
        }
    }
    for name in ["broken.xlsx", "broken.docx", "broken.ods"] {
        assert!(matches!(
            snapshot(name, b"broken".to_vec()).content,
            PreviewContent::Unavailable(UnavailableReason::Document)
        ));
    }
}

#[cfg(feature = "documents")]
#[test]
fn document_row_and_column_clipping_reports_actual_extra_content() {
    for (rows, cols, clipped_rows, clipped_cols) in [
        (2000, 2, false, false),
        (2001, 2, true, false),
        (2, 50, false, false),
        (2, 51, false, true),
    ] {
        let row = vec!["x"; cols].join(",") + "\n";
        match snapshot("table.csv", row.repeat(rows).into_bytes()).content {
            PreviewContent::Document(document) => {
                assert_eq!(document.truncation.rows, clipped_rows);
                assert_eq!(document.truncation.columns, clipped_cols);
                assert!(!document.truncation.characters);
            }
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(feature = "documents")]
#[test]
fn document_character_clipping_respects_chinese_boundaries_and_exact_limit() {
    for (cell, clipped) in [
        ("中".repeat(100_000), false),
        ("a".repeat(199_999), false),
        ("中".repeat(200_001), true),
    ] {
        match snapshot("table.csv", cell.into_bytes()).content {
            PreviewContent::Document(document) => {
                assert_eq!(document.truncation.characters, clipped);
                assert_eq!(document.text.contains("内容过长"), clipped);
                assert!(!document.text.contains('�'));
            }
            other => panic!("{other:?}"),
        }
    }
}
