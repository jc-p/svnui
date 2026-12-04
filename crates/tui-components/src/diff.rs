//! 有界 unified diff 展示：接收已生成的文本，不执行版本控制或文件命令。
//!
//! 未识别的行保留原文；语义颜色、输入预算和阅读器外部提示由宿主提供。

mod intraline;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::reader::{TextReader, MAX_LAYOUT_LINES};

pub const DEFAULT_MAX_DIFF_LINES: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffLimits {
    pub max_lines: usize,
}
impl Default for DiffLimits {
    fn default() -> Self {
        Self {
            max_lines: DEFAULT_MAX_DIFF_LINES,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffStyle {
    pub added: Style,
    pub removed: Style,
    pub header: Style,
    pub context: Style,
}
impl Default for DiffStyle {
    fn default() -> Self {
        Self {
            added: Style::default().fg(Color::Green),
            removed: Style::default().fg(Color::Red),
            header: Style::default().fg(Color::Cyan),
            context: Style::default().add_modifier(Modifier::DIM),
        }
    }
}

pub struct DiffDocument {
    lines: Vec<Line<'static>>,
    truncated: bool,
}
impl DiffDocument {
    pub fn new(raw: &str, style: DiffStyle) -> Self {
        Self::with_limits(raw, style, DiffLimits::default())
    }

    pub fn with_limits(raw: &str, style: DiffStyle, limits: DiffLimits) -> Self {
        let mut source = raw.lines();
        let mut lines: Vec<_> = source
            .by_ref()
            .take(limits.max_lines.min(MAX_LAYOUT_LINES))
            .map(|line| colorize(line, style))
            .collect();
        let truncated = source.next().is_some();
        // 行内强调沿用有界计算与退回整行着色策略，不改写增删行的文本。
        intraline::highlight(&mut lines);
        Self { lines, truncated }
    }

    pub fn lines(&self) -> &[Line<'static>] {
        &self.lines
    }
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }
    pub fn into_lines(self) -> Vec<Line<'static>> {
        self.lines
    }

    /// 标准 @@ 导航锚点交给共享阅读器；应用额外的块类型由宿主另行标记。
    pub fn into_reader(self) -> TextReader {
        let anchors = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                line.spans
                    .first()?
                    .content
                    .starts_with("@@")
                    .then_some(index as u16)
            })
            .collect();
        let mut reader = TextReader::new(self.lines);
        reader.set_anchors(anchors);
        reader
    }
}

fn colorize(line: &str, style: DiffStyle) -> Line<'static> {
    let selected = if line.starts_with("+++") || line.starts_with("---") {
        style.context
    } else if line.starts_with('+') {
        style.added
    } else if line.starts_with('-') {
        style.removed
    } else if line.starts_with("@@") || line.starts_with("===") || line.starts_with("Index:") {
        style.header
    } else {
        style.context
    };
    Line::from(Span::styled(line.to_string(), selected))
}
