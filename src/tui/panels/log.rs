//! 提交历史。
//!
//! `L` 打开工作副本历史，`l` 打开当前路径历史。列表里 Enter 看版本 diff（`-v` 才拿得到改动文件，
//! 所以延迟到选中时再取，避免第一次打开就跑全量 verbose）。

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{
        Borders, List, ListItem, ListState, Paragraph,
        ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use crate::domain::LogEntry;
use crate::tui::theme;

pub struct LogPanel {
    /// 完整列表（不过滤）。
    entries: Vec<LogEntry>,
    /// 过滤后可见的**下标**。搜索时用它，避免 clone 整个 Vec。
    visible: Vec<usize>,
    /// 本地过滤词（小写）。设置它会**真的过滤** visible。
    filter: Option<String>,
    /// 服务端搜索词。只用于标题显示，**不过滤**。
    ///
    /// 用 `svn log --search` 时结果已经是服务器筛过的，
    /// 再本地过滤一遍属于重复劳动，还可能因为大小写差异误杀。
    /// 但标题得让用户知道"当前看的是搜索结果"，所以单独记一个。
    server_search: Option<String>,
    /// None 为整个工作副本；路径范围同时显示在标题和空结果状态中。
    path: Option<String>,
    state: ListState,
    /// 选中版本的改动文件（懒加载）。
    detail: Option<Vec<String>>,
    /// 当前在看的修订号，避免重复请求。
    detail_rev: Option<u64>,
    /// 区间对比的基准版本（`d` 标记）。
    ///
    /// 单版本 diff（Enter）回答"这一版改了什么"；
    /// "这两个版本之间到底动了多少"只能靠区间。
    mark: Option<u64>,
}


impl LogPanel {
    pub fn new(entries: Vec<LogEntry>) -> Self {
        let mut state = ListState::default();
        if !entries.is_empty() {
            state.select(Some(0));
        }
        let visible = (0..entries.len()).collect();
        Self {
            entries,
            visible,
            filter: None,
            server_search: None,
            path: None,
            state,
            detail: None,
            detail_rev: None,
            mark: None,
        }
    }

    /// 设置搜索词（None 或空串 = 不过滤）。
    ///
    /// 搜 message / 作者 / 版本号 —— 找某个提交时最常用这三个。
    pub fn set_filter(&mut self, f: Option<String>) {
        self.filter = f.map(|s| s.to_lowercase()).filter(|s| !s.is_empty());
        // 两者互斥：本地一过滤，服务端结果就不再是"当前视图"了
        if self.filter.is_some() {
            self.server_search = None;
        }
        self.rebuild_visible();
    }

    /// 标记"这批结果是服务端搜 `kw` 得来的"。
    /// 只影响标题，不过滤。
    pub fn set_server_search(&mut self, kw: Option<String>) {
        self.server_search = kw.filter(|s| !s.trim().is_empty());
        self.filter = None;
        self.rebuild_visible();
    }

    pub fn server_search(&self) -> Option<&String> {
        self.server_search.as_ref()
    }

    pub fn set_path(&mut self, path: Option<String>) {
        self.path = path;
    }

    /// 追加更多历史（"加载更多"）。
    ///
    /// 去重按 revision：svn 可能在两次查询之间产生了新提交，
    /// 导致翻页时同一个版本号出现两次。
    pub fn extend(&mut self, more: Vec<LogEntry>) {
        let have: std::collections::HashSet<u64> =
            self.entries.iter().map(|e| e.revision).collect();
        for e in more {
            if !have.contains(&e.revision) {
                self.entries.push(e);
            }
        }
        self.rebuild_visible();
    }

    pub fn filter(&self) -> Option<&String> {
        self.filter.as_ref()
    }

    fn rebuild_visible(&mut self) {
        self.visible = match &self.filter {
            None => (0..self.entries.len()).collect(),
            Some(f) => self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.msg.to_lowercase().contains(f)
                        || e.author.to_lowercase().contains(f)
                        || e.revision.to_string().contains(f)
                })
                .map(|(i, _)| i)
                .collect(),
        };
        if self.visible.is_empty() {
            self.state.select(None);
        } else {
            let cur = self.state.selected().unwrap_or(0).min(self.visible.len() - 1);
            self.state.select(Some(cur));
        }
    }

    /// 当前已加载多少条。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 基准版本。
    pub fn mark(&self) -> Option<u64> {
        self.mark
    }

    /// 标记/取消基准版本。重复标记同一个版本视为取消。
    pub fn toggle_mark(&mut self, rev: u64) -> bool {
        if self.mark == Some(rev) {
            self.mark = None;
            return false;
        }
        self.mark = Some(rev);
        true
    }

    pub fn selected_rev(&self) -> Option<u64> {
        self.state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.entries.get(i))
            .map(|e| e.revision)
    }

    pub fn need_detail(&self) -> Option<u64> {
        let rev = self.selected_rev()?;
        if self.detail_rev == Some(rev) {
            None
        } else {
            Some(rev)
        }
    }

    pub fn set_detail(&mut self, rev: u64, lines: Vec<String>) {
        // 快速切换版本时，上一版本的详情可能后到，不能覆盖当前版本。
        if self.selected_rev() != Some(rev) {
            return;
        }
        self.detail_rev = Some(rev);
        self.detail = Some(lines);
    }

    /// 选中项变了：清掉上一版的改动文件。
    ///
    /// 不清的话右栏会短暂显示**上一个版本**的改动文件，
    /// 配上新版本的标题 —— 数据张冠李戴，比白屏更难发现问题。
    fn on_selection_changed(&mut self) {
        self.detail = None;
        self.detail_rev = None;
    }

    pub fn move_up(&mut self) {
        let i = match self.state.selected() {
            Some(i) if i > 0 => i - 1,
            Some(_) => return,
            None if !self.visible.is_empty() => 0,
            None => return,
        };
        self.state.select(Some(i));
        self.on_selection_changed();
    }

    pub fn move_down(&mut self) {
        if self.visible.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) if i + 1 < self.visible.len() => i + 1,
            Some(_) => return,
            None => 0,
        };
        self.state.select(Some(i));
        self.on_selection_changed();
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        theme::clear(f, area);

        // 左栏固定 28 列：内容就是 "2026-05-12 pengjiecheng"，定宽，
        // 用百分比的话终端一宽就多余、一窄又挤。
        //   - 10 日期 + 1 空格 + 12 作者 = 23
        //   - +2 边框 + 1 滚动条 + 2 余量 = 28
        //
        // 作者给 12 是因为常见账号名就是这么长（`pengjiecheng`），
        // 之前 8 会截成 `pengjie...` —— 同一批人就分不清谁是谁了。
        //
        // 终端太窄时退回百分比：固定 28 列会把右栏挤没了，
        // 宁可左栏跟着缩。
        let left_w = if area.width >= 78 { 28 } else { (area.width / 3).max(16) };
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(left_w), Constraint::Min(20)])
            .split(area);

        // ── 左：提交列表
        let items: Vec<ListItem> = self
            .visible
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| {
                // 只显示 日期 + 提交人。
                //
                // message 已移到右上块完整显示 —— 列表里塞它也放不下几个字，
                // 而右栏按上下分块后有整块空间，多行都能看完。
                // 这里只剩两列定宽内容，所以左栏可以用**固定宽度**（见下）。
                ListItem::new(Line::from(vec![
                    // 日期用白色，不能用 dim()：
                    // 高亮行是 bg(DarkGray)，dim 的前景色也是 DarkGray，
                    // 深灰叠深灰 = 选中行上日期直接消失。
                    Span::styled(
                        e.date.get(..10).unwrap_or(&e.date).to_string(),
                        theme::Theme::body(),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        format!("{:<12}", truncate(&e.author, 12)),
                        theme::Theme::author(),
                    ),
                ]))
            })
            .collect();

        let scope = self.path.as_deref().unwrap_or("整个工作副本");
        let title = match (&self.filter, &self.server_search) {
            (Some(f), _) => format!(" 提交历史（搜索：{}，{} 条）", f, self.visible.len()),
            (None, Some(kw)) => {
                format!(" 提交历史（搜索：{}，{} 条）", kw, self.entries.len())
            }
            (None, None) => format!(" 提交历史（{} 条）", self.entries.len()),
        };
        // 基准版本要看得见：不然按 D 时用户不知道自己在跟谁比。
        let title = match self.mark {
            Some(m) => format!("{title} · 基准 r{m}，按 D 与当前版本对比"),
            None => title,
        };
        let revert_hint = if self.path.is_some() { "" } else { " | r 回退到此版本" };
        // 路径和操作提示放在宽详情栏，避免被固定 28 列的列表截断。
        let shortcuts = format!(" j/k 移动 | Enter 改动 | d 基准 | D 对比{revert_hint} | R 刷新 | / 搜索 | N 更早 | Esc 返回 ");
        let list_block = theme::block()
            .borders(Borders::ALL)
            .title(title)
            .border_style(theme::Theme::border_active());

        let list = List::new(items)
            .block(list_block)
            .highlight_style(theme::Theme::selected());

        f.render_stateful_widget(list, cols[0], &mut self.state);

        // 滚动条：不加的话长列表根本看不出有多少条
        if self.visible.len() as u16 > cols[0].height.saturating_sub(2) {
            let mut sb = ScrollbarState::new(self.visible.len())
                .position(self.state.selected().unwrap_or(0));
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                cols[0],
                &mut sb,
            );
        }

        // ── 右：选中版本的详情
        // 搜不到时明确提示，别让人以为界面坏了
        if self.visible.is_empty() {
            let block = theme::block()
                .borders(Borders::ALL)
                .title(format!(" {scope} · 提交历史"))
                .title_bottom(Line::from(shortcuts).alignment(Alignment::Right))
                .border_style(theme::Theme::border_active());
            let inner = block.inner(cols[1]);
            f.render_widget(block, cols[1]);
            f.render_widget(
                theme::empty_state("没有匹配的提交", &["按 / 换个关键词；按 R 刷新"]),
                inner,
            );
            return;
        }

        // ── 右栏内容：本地信息立即渲染，联网部分作为补充
        //
        // 之前右栏只有"改动文件"，必须等 `svn log -r N -v` 回来才有内容，
        // 移动光标时一路白屏 —— 大仓库上就是"卡"。
        // 现在改成：author / 日期 / 完整 message 全部来自**本地已有数据**，
        // 选中即出，零延迟；改动文件异步加载完再追加到下面。
        let sel = self
            .state
            .selected()
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.entries.get(i));

        let mut detail: Vec<Line> = Vec::new();
        if let Some(e) = sel {
            detail.push(Line::from(Span::styled(
                format!(" {}    {}", e.date.get(..16).unwrap_or(&e.date), e.author),
                theme::Theme::dim(),
            )));
            detail.push(Line::from(""));
            // 完整 message（多行都显示），不是只有首行
            for l in e.msg.lines() {
                detail.push(Line::from(Span::raw(format!(" {}", l))));
            }
            detail.push(Line::from(""));
            match &self.detail {
                Some(lines) if !lines.is_empty() => {
                    detail.push(Line::from(Span::styled(
                        format!(" 本次提交的全部改动文件（{}）", lines.len()),
                        theme::Theme::props(),
                    )));
                    for l in lines {
                        detail.push(colorize_path(l));
                    }
                }
                Some(_) => {
                    detail.push(Line::from(Span::styled(
                        " 该版本没有文件改动记录",
                        theme::Theme::dim(),
                    )));
                }
                None => {
                    detail.push(Line::from(Span::styled(
                        " 正在读取改动文件…",
                        theme::Theme::dim(),
                    )));
                }
            }
        } else {
            detail.push(Line::from(Span::styled(" 读取中…", theme::Theme::dim())));
        }

        // 版本号移到标题：左列不显示了，但看详情时要能看到是哪个版本
        let title = match sel {
            Some(e) => format!(
                " {scope} · r{} · {} ",
                e.revision,
                truncate(&e.author, 12)
            ),
            None => format!(" {scope} · 详情 "),
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(title)
            .title_bottom(Line::from(shortcuts).alignment(Alignment::Right))
            .border_style(theme::Theme::border());

        // 详情也加滚动条
        let inner_h = cols[1].height.saturating_sub(2) as usize;
        // 先算长度：Text::from 会 move 掉 detail，之后就借不到了
        let detail_len = detail.len();
        let mut sb_state = ScrollbarState::new(detail_len.saturating_sub(inner_h));

        f.render_widget(
            Paragraph::new(ratatui::text::Text::from(detail)).block(block),
            cols[1],
        );
        if detail_len > inner_h {
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                cols[1],
                &mut sb_state,
            );
        }
    }
}

/// `-v` 输出形如 `   M /trunk/src/a.txt`，按动作字母着色。
fn colorize_path(l: &str) -> Line<'static> {
    let t = l.trim_start();
    let style = match t.chars().next() {
        Some('A') => theme::Theme::added(),
        Some('D') => theme::Theme::deleted(),
        Some('M') => theme::Theme::modified(),
        Some('R') => theme::Theme::structural(),
        _ => theme::Theme::dim(),
    };
    Line::from(Span::styled(l.to_string(), style))
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(rev: u64) -> LogEntry {
        LogEntry {
            revision: rev,
            author: "a".into(),
            date: "2026-01-01".into(),
            msg: "m".into(),
            paths: Vec::new(),
        }
    }

    #[test]
    fn path_history_title_empty_state_and_late_detail_keep_their_scope() {
        let mut panel = LogPanel::new(vec![entry(10), entry(9)]);
        panel.set_path(Some("tracked/记录 @.txt".into()));
        panel.set_detail(9, vec!["迟到的其他版本详情".into()]);
        assert!(panel.detail.is_none());
        panel.set_detail(10, vec![" M tracked/记录 @.txt".into()]);
        assert!(panel.detail.is_some());
        let mut terminal = ratatui::Terminal::new(
            ratatui::backend::TestBackend::new(240, 24)
        ).unwrap();
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        // 宽字符占用的续格带有空白，文本断言忽略这些布局格。
        let text: String = frame.buffer.content.iter().flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace()).collect();
        assert!(text.contains("tracked/记录@.txt"));
        assert!(!text.contains("r回退到此版本"));
        assert!(text.contains("本次提交的全部改动文件"));
        panel.set_filter(Some("不存在的提交".into()));
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        let text: String = frame.buffer.content.iter().flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace()).collect();
        assert!(text.contains("tracked/记录@.txt"));
        assert!(text.contains("没有匹配的提交"));
        let mut root_panel = LogPanel::new(vec![entry(10)]);
        let frame = terminal.draw(|f| root_panel.render(f, f.area())).unwrap();
        let text: String = frame.buffer.content.iter().flat_map(|cell| cell.symbol().chars())
            .filter(|c| !c.is_whitespace()).collect();
        assert!(text.contains("整个工作副本"));
        assert!(text.contains("r回退到此版本"));
    }

    /// 标记是"开关"：同一个版本再按一次应该取消，
    /// 否则用户改主意想换个基准时得先 Esc 重进。
    #[test]
    fn mark_toggles_and_reports_its_state() {
        let mut panel = LogPanel::new(vec![entry(10), entry(11), entry(12)]);
        assert_eq!(panel.mark(), None);
        assert!(panel.toggle_mark(11));
        assert_eq!(panel.mark(), Some(11));
        assert!(panel.toggle_mark(12), "换个基准直接生效，不用先取消");
        assert_eq!(panel.mark(), Some(12));
        assert!(!panel.toggle_mark(12), "同一个版本再按一次 = 取消");
        assert_eq!(panel.mark(), None);
    }
}
