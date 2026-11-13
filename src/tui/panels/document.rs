//! 旧文档入口兼容层；实际加载与解析由组件库负责。
use std::path::Path;
use tui_components::preview::{self, PreviewContent};
pub fn is_document(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "csv" | "tsv" | "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" | "docx"
            )
        })
}
/// 仅返回可解析的文档正文；读取错误或不支持的文件返回 None。
pub fn extract(path: &Path) -> Option<String> {
    match preview::load(path).ok()?.content {
        PreviewContent::Document(document) => Some(document.text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn is_document_recognizes_office_extensions() {
        assert!(is_document(Path::new("a.xlsx")));
        assert!(is_document(Path::new("a.XLSX")));
        assert!(is_document(Path::new("a.csv")));
        assert!(is_document(Path::new("a.docx")));
        assert!(!is_document(Path::new("a.txt")));
        assert!(!is_document(Path::new("a.rs")));
    }

    #[test]
    fn old_extract_entry_uses_bounded_component_document_loader() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("table.csv");
        std::fs::write(&path, "name,value\n中文,42\n").unwrap();
        assert!(extract(&path).unwrap().contains("中文"));
        assert!(extract(&tmp.path().join("missing.docx")).is_none());
    }
}
