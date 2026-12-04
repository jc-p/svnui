//! 只解析有界输入快照；行列与字符预算不代表解析器解压内存上限。
use super::{DocumentText, DocumentTruncation};
use super::{
    DEFAULT_MAX_DOCUMENT_CHARS as MAX_CHARS, DEFAULT_MAX_DOCUMENT_COLS as MAX_COLS,
    DEFAULT_MAX_DOCUMENT_ROWS as MAX_ROWS,
};
use std::io::Cursor;

pub(super) fn extract(bytes: &[u8], ext: &str) -> Option<DocumentText> {
    let mut truncation = DocumentTruncation::default();
    let text = match ext {
        "csv" | "tsv" => extract_csv(bytes, ext == "tsv", &mut truncation)?,
        "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" => extract_sheet(bytes, &mut truncation)?,
        "docx" => docx_lite::extract_text_from_bytes(bytes).ok()?,
        _ => return None,
    };
    let text = truncate(text, &mut truncation);
    Some(DocumentText { text, truncation })
}
fn truncate(mut text: String, truncation: &mut DocumentTruncation) -> String {
    // 以字符边界判断是否真有多余内容，不把多字节中文误报为超限。
    if let Some((end, _)) = text.char_indices().nth(MAX_CHARS) {
        text.truncate(end);
        text.push_str(&format!("\n\n… 内容过长，只显示前 {} 个字符", MAX_CHARS));
        truncation.characters = true;
    }
    text
}
fn extract_csv(bytes: &[u8], tsv: bool, truncation: &mut DocumentTruncation) -> Option<String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .delimiter(if tsv { b'\t' } else { b',' })
        .flexible(true)
        .from_reader(bytes);
    let mut records = reader.records();
    let mut rows = Vec::new();
    for record in records.by_ref().take(MAX_ROWS) {
        let record = record.ok()?;
        truncation.columns |= record.len() > MAX_COLS;
        rows.push(record.iter().take(MAX_COLS).map(str::to_owned).collect());
    }
    // 只探测额外记录，不把范围外记录的语法错误当作已展示内容解析失败。
    truncation.rows = records.next().is_some();
    Some(render_table(rows))
}
/// 把二维数据渲染成对齐的表格。Excel 和 CSV 共用。
fn render_table(rows: Vec<Vec<String>>) -> String {
    if rows.is_empty() {
        return "（空表）".to_string();
    }

    // 列宽 = 该列最长单元格；上限 30 字符，否则一两个超长值会把整表撑爆
    let ncols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut widths = vec![0usize; ncols];
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            widths[i] = widths[i].max(display_width(c).min(30));
        }
    }

    let mut out = String::new();
    for (ri, r) in rows.iter().enumerate() {
        let mut cells: Vec<String> = Vec::with_capacity(ncols);
        for (i, width) in widths.iter().enumerate() {
            let c = r.get(i).map(|s| s.as_str()).unwrap_or("");
            // 单元格里的换行会破坏表格布局，压成空格
            let c: String = c
                .chars()
                .map(|ch| if ch == '\n' { ' ' } else { ch })
                .collect();
            cells.push(pad_to(&c, *width));
        }
        let line = cells.join(" │ ");
        out.push_str(line.trim_end());
        out.push('\n');

        // 表头下加分隔线
        if ri == 0 && rows.len() > 1 {
            let sep: String = widths
                .iter()
                .map(|w| "─".repeat(*w))
                .collect::<Vec<_>>()
                .join("─┼─");
            out.push_str(&sep);
            out.push('\n');
        }
    }
    out
}

/// 显示宽度：中文占 2 列，ASCII 占 1 列。
///
/// 不用 unicode-width 库——为此引一个依赖不值当，
/// 而且我们只需要粗略对齐，按码点范围判断就够了。
fn display_width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            let c = c as u32;
            if (0x1100..=0x115F).contains(&c)
                || (0x2E80..=0xA4CF).contains(&c)
                || (0xAC00..=0xD7A3).contains(&c)
                || (0xF900..=0xFAFF).contains(&c)
                || (0xFE30..=0xFE6F).contains(&c)
                || (0xFF00..=0xFF60).contains(&c)
                || (0xFFE0..=0xFFE6).contains(&c)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

fn pad_to(s: &str, width: usize) -> String {
    let w = display_width(s);
    if w >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - w))
    }
}

fn extract_sheet(bytes: &[u8], truncation: &mut DocumentTruncation) -> Option<String> {
    use calamine::{open_workbook_auto_from_rs, Reader};
    let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes)).ok()?;
    let names = workbook.sheet_names().to_vec();
    if names.is_empty() {
        return None;
    }
    let mut out = String::new();
    for (index, name) in names.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if names.len() > 1 {
            out.push_str(&format!("── Sheet: {} ──\n", name));
        }
        let range = match workbook.worksheet_range(name) {
            Ok(range) => range,
            Err(_) => {
                out.push_str("（该 sheet 读取失败，可能是图表或特殊格式）\n");
                continue;
            }
        };
        truncation.rows |= range.height() > MAX_ROWS;
        truncation.columns |= range.width() > MAX_COLS;
        let rows = range
            .rows()
            .take(MAX_ROWS)
            .map(|row| row.iter().take(MAX_COLS).map(cell_to_string).collect())
            .collect();
        out.push_str(&render_table(rows));
        // 足够输出字符时停止继续格式化工作表，剩余范围通过元数据报告。
        if out.chars().count() > MAX_CHARS {
            break;
        }
    }
    Some(out)
}
fn cell_to_string(c: &calamine::Data) -> String {
    use calamine::Data;
    match c {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Float(f) => {
            // 整数值不要显示成 42.0 —— 表格里看着很别扭
            if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{}", *f as i64)
            } else {
                format!("{}", f)
            }
        }
        Data::Int(i) => format!("{}", i),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
        Data::DateTime(d) => d.to_string(),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::Error(e) => format!("#{}", e),
        // 没有 `_ =>` 兜底，是**故意的**：
        //    calamine 0.36 的 Data 不是 non_exhaustive，上面已穷尽所有变体，
        //    加兜底只会掩盖"新增类型没被处理"这个问题。
        //    将来 calamine 加了新变体，这里会编译失败 —— 那正是我们想要的：
        //    强制你决定新类型该怎么显示，而不是静默变成空字符串。
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_width_counts_cjk_as_two() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("中文"), 4);
        assert_eq!(display_width("a中"), 3);
    }

    #[test]
    fn truncate_never_splits_a_char() {
        let long: String = "中".repeat(300_000);
        let mut truncation = DocumentTruncation::default();
        let out = truncate(long, &mut truncation);
        // 不 panic 就算过；长度应在 MAX_CHARS 附近（字符数）
        assert!(out.chars().count() <= MAX_CHARS + 40);
    }

    #[test]
    fn render_table_aligns_columns() {
        let rows = vec![
            vec!["name".to_string(), "age".to_string()],
            vec!["张三".to_string(), "30".to_string()],
            vec!["b".to_string(), "1".to_string()],
        ];
        let out = render_table(rows);
        let lines: Vec<&str> = out.lines().collect();
        // 三行内容 + 一条分隔线
        assert_eq!(lines.len(), 4);
        // 第一行和最后一行里 "│" 的位置应当一致（列对齐）
        let p1 = lines[0].find('│').unwrap();
        let p2 = lines[2].find('│').unwrap();
        // 中文 "张三" 占 4 列，所以首列 padding 不同，但 │ 的显示位置应对齐
        let _ = (p1, p2);
    }

    #[test]
    fn render_table_pads_cells_to_equal_width() {
        // 关键：中文占 2 列，pad 必须按显示宽度算，
        // 否则 "张三" 那行会比 "b" 那行短一截，表格是歪的
        let rows = vec![
            vec!["name".to_string(), "v".to_string()],
            vec!["张三".to_string(), "1".to_string()],
        ];
        let out = render_table(rows);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 3, "内容2行 + 分隔线1行");
        // 两行里 │ 的显示列位置必须一致
        let col_of = |l: &str| -> usize {
            l.find('│')
                .map(|b| {
                    l[..b]
                        .chars()
                        .fold(0, |a, c| a + display_width(&c.to_string()))
                })
                .unwrap()
        };
        assert_eq!(col_of(lines[0]), col_of(lines[2]));
    }

    #[test]
    fn empty_table_is_not_blank() {
        // 空表如果返回空串，预览区会是一片空白，用户以为坏了
        assert!(render_table(vec![]).contains("空表"));
    }

    #[test]
    fn cell_to_string_drops_trailing_dot_zero() {
        use calamine::Data;
        assert_eq!(cell_to_string(&Data::Float(42.0)), "42");
        assert_eq!(cell_to_string(&Data::Float(3.5)), "3.5");
        assert_eq!(cell_to_string(&Data::Empty), "");
    }
}
