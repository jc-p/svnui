//! 分类快捷键帮助；只负责查阅，不把任何操作传递到背后的面板。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    text::{Line, Span},
    widgets::{
        Borders, List, ListItem, ListState, Paragraph, ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use crate::tui::{keymap::KeyMap, theme};

struct Group {
    title: &'static str,
    keys: Vec<(String, String)>,
}

const GROUP_TITLES: &[&str] = &[
    "常用",
    "导航",
    "查看",
    "搜索",
    "提交",
    "本人历史",
    "改动",
    "子面板",
    "其他",
];

/// 绑定由引擎提供；此处只补输入、安全约定及不属于动作映射的说明。
fn groups_for(bindings: &KeyMap) -> Vec<Group> {
    let mut groups: Vec<Group> = GROUP_TITLES
        .iter()
        .map(|&title| Group {
            title,
            keys: Vec::new(),
        })
        .collect();
    for entry in bindings.help_entries() {
        let category = GROUP_TITLES
            .iter()
            .position(|title| *title == entry.category)
            .unwrap_or_else(|| match entry.action.split('.').next().unwrap_or("") {
                "global" => 0,
                "navigation" | "preview" => 1,
                "browse" => 2,
                "search" => 3,
                "commit" => 4,
                "personal" => 5,
                "history" | "workflow" | "repo" | "checkout" => 7,
                _ => 8,
            });
        groups[category].keys.push((
            entry.keys,
            format!("{}（{}） · 配置：{}", entry.description, entry.context, entry.action),
        ));
    }
    let notes: &[(&str, &[(&str, &str)])] = &[
        (
            "常用",
            &[
                ("Esc", "逐层返回或清空过滤；主面板停留，不退出"),
                (
                    "输入保护",
                    "文字输入中 q、?、v 等都作为正文；有修饰键的映射才执行动作",
                ),
                (
                    "动作映射",
                    "这里显示当前生效的映射；空数组可禁用动作入口，Esc 始终保留",
                ),
            ],
        ),
        (
            "导航",
            &[
                ("Esc", "从预览返回文件树，保留过滤及滚动位置"),
                ("阅读位置", "全文与 diff 分别保存位置；全屏返回后继续阅读"),
            ],
        ),
        ("查看", &[("Esc", "清空过滤；无过滤时停留主面板")]),
        (
            "搜索",
            &[
                ("Enter", "确认搜索并保留过滤；历史搜索会查询服务端"),
                ("Esc", "取消搜索并清除过滤；预览搜索恢复原查询和位置"),
            ],
        ),
        (
            "提交",
            &[
                ("Enter", "在提交说明中换行，不执行提交"),
                ("Esc", "返回文件树并保留草稿，通过提交入口继续编辑"),
                (
                    "提交范围",
                    "勾选项决定提交范围；未勾选时打开提交框会选择全部可提交改动",
                ),
            ],
        ),
        (
            "本人历史",
            &[
                (
                    "Enter（用户名）",
                    "查询当前项目中该作者的提交，精确匹配且区分大小写",
                ),
                ("Enter（记录）", "从提交框进入时插入光标处；主面板入口只读"),
                ("Esc", "返回原面板；不清空草稿，不自动提交"),
            ],
        ),
        (
            "改动",
            &[
                (
                    "高危删除",
                    "删除版本项及本地文件；高危，先核对清单并明确确认",
                ),
                ("中危移除", "只移出版本控制，保留本地文件；中危"),
                (
                    "刷新 / 撤销",
                    "刷新不执行还原；撤销会丢弃选中范围内的本地改动",
                ),
            ],
        ),
        (
            "子面板",
            &[
                (
                    "确认 · Y",
                    "高危操作必须明确按 Y；丢弃改动及分支操作中 Enter 是取消",
                ),
                (
                    "路径历史",
                    "历史查询保持当前路径范围，不允许回退整个工作副本",
                ),
                (
                    "确认字段 / 清单",
                    "可切换字段、开关及裁剪条目；执行前核对完整范围",
                ),
                (
                    "冲突预览",
                    "可比较并选择保留现状、我的或服务器版本；执行前确认范围",
                ),
            ],
        ),
        (
            "其他",
            &[
                ("退出入口", "退出主面板；阅读面板返回上层，输入框正常输入"),
                (
                    "svnui config",
                    "查看配置状态；--init 生成，--path 显示路径；修改映射后重启",
                ),
                ("svnui probe", "检查 SVN 路径、版本、工作副本和能力"),
                ("svnui login", "登录并缓存 SVN 凭据；auth 列出已缓存凭据"),
                ("svnui llm", "检查模型配置；--test 会实际请求模型服务"),
            ],
        ),
    ];
    for &(title, rows) in notes {
        let group = groups
            .iter_mut()
            .find(|group| group.title == title)
            .unwrap();
        group.keys.extend(
            rows.iter()
                .map(|&(key, description)| (key.to_owned(), description.to_owned())),
        );
    }
    groups
}

pub struct HelpPanel {
    groups: Vec<Group>,
    group: usize,
    scroll: usize,
    viewport: usize,
    total: usize,
}

impl Default for HelpPanel {
    fn default() -> Self {
        Self::with_bindings(&KeyMap::default())
    }
}

impl HelpPanel {
    pub(crate) fn with_bindings(bindings: &KeyMap) -> Self {
        Self {
            groups: groups_for(bindings),
            group: 0,
            scroll: 0,
            viewport: 0,
            total: 0,
        }
    }

    /// 帮助消费所有输入，只有明确的关闭键返回 true。
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let page = self.viewport.saturating_sub(1).max(1);
        match key.code {
            KeyCode::Esc | KeyCode::F(1) => return true,
            KeyCode::Char('q' | '?')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                return true;
            }
            // 方向键与 j/k 都对应左侧分类，说明内容通过翻页键阅读。
            KeyCode::Tab | KeyCode::Right | KeyCode::Down | KeyCode::Char('j') => {
                self.select_group((self.group + 1) % self.groups.len())
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Up | KeyCode::Char('k') => {
                self.select_group((self.group + self.groups.len() - 1) % self.groups.len());
            }
            KeyCode::Char(ch @ '1'..='9') if key.modifiers.is_empty() => {
                let index = (ch as u8 - b'1') as usize;
                if index < self.groups.len() {
                    self.select_group(index);
                }
            }
            KeyCode::PageDown => self.scroll = self.scroll.saturating_add(page),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = self.max_scroll(),
            _ => {}
        }
        self.scroll = self.scroll.min(self.max_scroll());
        false
    }

    fn select_group(&mut self, group: usize) {
        self.group = group;
        // 分类切换后不能沿用上一组的滚动范围，下一帧再按实际宽度计算。
        self.scroll = 0;
        self.total = 0;
    }

    fn max_scroll(&self) -> usize {
        self.total.saturating_sub(self.viewport)
    }

    fn rows(&self, width: u16) -> Vec<Line<'static>> {
        let group = &self.groups[self.group];
        let mut lines = Vec::new();
        let key_width = group
            .keys
            .iter()
            .map(|(key, _)| theme::display_width(key))
            .max()
            .unwrap_or(0)
            .clamp(14, 24);
        for (key, desc) in &group.keys {
            if width >= 58 {
                // 自定义别名可能很长，按显示列同时折行，不能让键位挤出说明列。
                let desc_width = width.saturating_sub(key_width as u16 + 3);
                let key_rows = super::notice::wrap_text(key, key_width as u16);
                let desc_rows = super::notice::wrap_text(desc, desc_width);
                for index in 0..key_rows.len().max(desc_rows.len()) {
                    let label = key_rows.get(index).map_or("", String::as_str);
                    let row = desc_rows.get(index).map_or("", String::as_str);
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!(
                                "{label}{}",
                                " ".repeat(key_width.saturating_sub(theme::display_width(label)))
                            ),
                            theme::Theme::props(),
                        ),
                        Span::raw("   "),
                        Span::styled(row.to_owned(), theme::Theme::text()),
                    ]));
                }
            } else {
                for row in super::notice::wrap_text(key, width) {
                    lines.push(Line::from(Span::styled(row, theme::Theme::props())));
                }
                for row in super::notice::wrap_text(desc, width.saturating_sub(2).max(1)) {
                    lines.push(Line::from(format!("  {row}")));
                }
                lines.push(Line::from(""));
            }
        }
        lines
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        theme::clear_popup(f, area);
        let width = area.width.saturating_sub(2);
        let keys = if width >= 90 {
            " 分类与翻页按键见“导航” · Esc 关闭 "
        } else if width >= 56 {
            " 导航映射见“导航” · Esc 关闭 "
        } else if width >= 28 {
            " 选择分类 · Esc 关闭 "
        } else {
            " Esc 关闭 "
        };
        let block = theme::block()
            .borders(Borders::ALL)
            .title(format!(
                " 快捷键 · {}/{} {} ",
                self.group + 1,
                self.groups.len(),
                self.groups[self.group].title
            ))
            .title_bottom(Line::from(theme::fit(keys, width as usize)).alignment(Alignment::Right))
            .border_style(theme::Theme::border_active());
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 3 || inner.height < 3 {
            self.viewport = 0;
            return;
        }
        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(2), Constraint::Min(1)])
            .split(inner);
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(if inner.width >= 90 {
                vec![Constraint::Length(18), Constraint::Min(1)]
            } else {
                vec![Constraint::Length(0), Constraint::Min(1)]
            })
            .split(sections[1]);
        if columns[0].width > 0 {
            let items: Vec<ListItem> = self
                .groups
                .iter()
                .enumerate()
                .map(|(index, group)| ListItem::new(format!("{}  {}", index + 1, group.title)))
                .collect();
            f.render_stateful_widget(
                List::new(items)
                    .highlight_symbol("› ")
                    .highlight_style(theme::Theme::selected())
                    .block(theme::block().borders(Borders::RIGHT)),
                columns[0],
                &mut ListState::default().with_selected(Some(self.group)),
            );
        }
        let body = Rect {
            x: columns[1].x + 1,
            width: columns[1].width.saturating_sub(2),
            ..columns[1]
        };
        let lines = self.rows(body.width);
        self.total = lines.len();
        self.viewport = body.height as usize;
        self.scroll = self.scroll.min(self.max_scroll());
        let end = self.scroll.saturating_add(self.viewport).min(self.total);
        let status = format!(
            " {} · {} 个快捷键 · {}–{end}/{} 行",
            self.groups[self.group].title,
            self.groups[self.group].keys.len(),
            self.scroll + 1,
            self.total
        );
        f.render_widget(
            Paragraph::new(theme::fit(&status, sections[0].width as usize))
                .style(theme::Theme::dim()),
            sections[0],
        );
        f.render_widget(
            Paragraph::new(
                lines
                    .into_iter()
                    .skip(self.scroll)
                    .take(self.viewport)
                    .collect::<Vec<_>>(),
            ),
            body,
        );
        if self.total > self.viewport {
            let mut state = ScrollbarState::new(self.total)
                .position(self.scroll)
                .viewport_content_length(self.viewport);
            f.render_stateful_widget(
                theme::scrollbar(ScrollbarOrientation::VerticalRight),
                columns[1],
                &mut state,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(text: &str) -> KeyMap {
        let value: toml::Value = toml::from_str(text).unwrap();
        let (bindings, warnings) = KeyMap::from_config(Some(&value));
        assert!(warnings.is_empty(), "合法映射不应回退：{warnings:?}");
        bindings
    }

    #[test]
    fn keymap_help_uses_effective_bindings_and_wraps_long_aliases() {
        let bindings = configured(
            "\"global.help\" = [\"ctrl+x 1\", \"ctrl+x 2\", \"ctrl+x 3\"]\n\"global.notice\" = []",
        );
        let mut panel = HelpPanel::with_bindings(&bindings);
        for entry in bindings.help_entries() {
            assert!(
                panel.groups.iter().any(|group| group
                    .keys
                    .iter()
                    .any(|(keys, description)| keys == &entry.keys
                        && description.starts_with(entry.description)
                        && description.contains(entry.action))),
                "帮助必须展示实际生效的动作：{}",
                entry.action
            );
        }
        assert!(panel
            .groups
            .iter()
            .any(|group| group.keys.iter().any(|(keys, _)| keys == "未绑定")));
        for width in [26, 58, 76, 120] {
            for index in 0..panel.groups.len() {
                panel.select_group(index);
                assert!(panel
                    .rows(width)
                    .iter()
                    .all(|line| line.width() <= width as usize));
            }
        }
        let defaults = HelpPanel::default();
        assert!(defaults
            .groups
            .iter()
            .flat_map(|group| &group.keys)
            .all(|(keys, _)| !(1..=5).any(|number| keys.contains(&format!("F{number}")))));
    }

    #[test]
    fn keymap_panels_render_runtime_bindings_instead_of_legacy_function_keys() {
        use crate::tui::panels::{
            commit::CommitPanel, commit_history::CommitHistoryPanel, notice::NoticePanel,
            workflow::WorkflowPanel,
        };
        use ratatui::{backend::TestBackend, Terminal};

        let bindings = configured("\"workflow.branch\" = [\"ctrl+x z\"]\n\"personal.edit_author\" = [\"ctrl+x 1\"]\n\"commit.submit\" = [\"ctrl+x 2\"]\n\"notice.copy\" = [\"ctrl+x y\"]");
        let mut terminal = Terminal::new(TestBackend::new(160, 32)).unwrap();
        let mut render = |draw: &mut dyn FnMut(&mut Frame)| {
            let frame = terminal.draw(|frame| draw(frame)).unwrap();
            frame
                .buffer
                .content
                .iter()
                .flat_map(|cell| cell.symbol().chars())
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
        };
        let workflow = WorkflowPanel::default();
        let text =
            render(&mut |frame| workflow.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+xz"));
        assert!(!text.contains("F1分支"));
        let mut history = CommitHistoryPanel::new("reader".into());
        let text =
            render(&mut |frame| history.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("SVN用户名") && text.contains("Enter查看历史"));
        history.query();
        let text =
            render(&mut |frame| history.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+x1修改用户名"));
        assert!(!text.contains("F2修改"));
        let mut commit = CommitPanel::new(vec!["file.rs".into()], None, Vec::new());
        let text = render(&mut |frame| commit.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+x2"));
        assert!(!text.contains("F3"));
        let mut notice =
            NoticePanel::new("wide message for configured notification copy shortcut".repeat(3));
        let text = render(&mut |frame| notice.render_with_bindings(frame, frame.area(), &bindings));
        assert!(text.contains("Ctrl+xy复制"));
        assert!(text.contains("Esc关闭"));
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn draw(panel: &mut HelpPanel, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        let frame = terminal.draw(|f| panel.render(f, f.area())).unwrap();
        frame
            .buffer
            .content
            .iter()
            .flat_map(|cell| cell.symbol().chars())
            .filter(|ch| !ch.is_whitespace() && !"│┃─╭╮╰╯".contains(*ch))
            .collect()
    }

    #[test]
    fn arrows_and_jk_select_categories_when_current_content_fits() {
        let mut panel = HelpPanel::default();
        for (up, down) in [
            (KeyCode::Up, KeyCode::Down),
            (KeyCode::Char('k'), KeyCode::Char('j')),
        ] {
            panel.select_group(panel.groups.len() - 1);
            draw(&mut panel, 140, 40);
            assert_eq!(panel.max_scroll(), 0, "复现截图中说明已全部显示的场景");
            assert!(!panel.handle_key(key(up)));
            assert_eq!(
                panel.group,
                panel.groups.len() - 2,
                "上键或 k 应切到上一个分类"
            );
            let text = draw(&mut panel, 140, 40);
            assert!(text.contains(panel.groups[panel.groups.len() - 2].title));
            assert!(!panel.handle_key(key(down)));
            assert_eq!(panel.group, panel.groups.len() - 1);
            panel.handle_key(key(down));
            assert_eq!(panel.group, 0, "分类导航与 Tab 一样循环切换");
            panel.handle_key(key(up));
            assert_eq!(panel.group, panel.groups.len() - 1);
            assert_eq!(panel.scroll, 0);
        }
    }

    #[test]
    fn every_category_is_reachable_and_resets_scroll() {
        let mut panel = HelpPanel::default();
        for index in 0..panel.groups.len() {
            panel.handle_key(key(KeyCode::Char(char::from(b'1' + index as u8))));
            let text = draw(&mut panel, 100, 24);
            assert_eq!(panel.group, index);
            assert!(text.contains(panel.groups[index].title));
            let first_key: String = panel.groups[index].keys[0]
                .0
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect();
            assert!(text.contains(&first_key));
            panel.handle_key(key(KeyCode::End));
        }
        panel.handle_key(key(KeyCode::Tab));
        assert_eq!(panel.group, 0);
        assert_eq!(panel.scroll, 0);
        panel.handle_key(key(KeyCode::BackTab));
        assert_eq!(panel.group, panel.groups.len() - 1);
        panel.handle_key(key(KeyCode::Right));
        assert_eq!(panel.group, 0);
    }

    #[test]
    fn all_descriptions_fit_and_can_be_read_after_resize() {
        let mut panel = HelpPanel::default();
        for (width, height) in [(30, 10), (64, 20), (100, 24), (140, 40)] {
            for index in 0..panel.groups.len() {
                panel.select_group(index);
                draw(&mut panel, width, height);
                let body_width = width - 4 - if width - 2 >= 90 { 18 } else { 0 };
                assert!(panel
                    .rows(body_width)
                    .iter()
                    .all(|line| line.width() <= body_width as usize));
                panel.handle_key(key(KeyCode::End));
                let text = draw(&mut panel, width, height);
                assert_eq!(panel.scroll, panel.max_scroll());
                let last = &panel.groups[index].keys.last().unwrap().1;
                let suffix: String = last
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let suffix: String = suffix.chars().filter(|ch| !ch.is_whitespace()).collect();
                assert!(
                    text.contains(&suffix),
                    "{width}×{height} / {} must show {suffix}: {text}",
                    panel.groups[index].title
                );
                assert!(text.contains("Esc"));
                panel.handle_key(key(KeyCode::Home));
                assert_eq!(panel.scroll, 0);
                if panel.total > panel.viewport {
                    panel.handle_key(key(KeyCode::PageDown));
                    assert!(panel.scroll > 0);
                    panel.handle_key(key(KeyCode::PageUp));
                    assert_eq!(panel.scroll, 0);
                }
            }
        }
        // 保留当前分类，从窄窗口底部放大后，滚动必须收敛到新的范围。
        panel.select_group(1);
        draw(&mut panel, 30, 10);
        panel.handle_key(key(KeyCode::End));
        draw(&mut panel, 140, 40);
        assert_eq!(panel.scroll, panel.max_scroll());
    }

    #[test]
    fn help_only_closes_on_explicit_close_keys() {
        let mut panel = HelpPanel::default();
        for code in [
            KeyCode::Enter,
            KeyCode::Char('C'),
            KeyCode::F(4),
            KeyCode::Down,
            KeyCode::Tab,
        ] {
            assert!(!panel.handle_key(key(code)));
        }
        for code in [
            KeyCode::Esc,
            KeyCode::Char('q'),
            KeyCode::Char('?'),
            KeyCode::F(1),
        ] {
            assert!(panel.handle_key(key(code)));
        }
    }

    fn desc_of(title: &str, key: &str) -> String {
        HelpPanel::default()
            .groups
            .iter()
            .find(|group| group.title == title)
            .unwrap()
            .keys
            .iter()
            .find(|(candidate, _)| candidate == key)
            .unwrap()
            .1
            .clone()
    }

    #[test]
    fn help_preserves_exit_draft_and_destructive_key_contracts() {
        assert!(desc_of("查看", "Esc").contains("停留主面板"));
        assert!(desc_of("提交", "Esc").contains("保留草稿"));
        assert!(desc_of("其他", "退出入口").contains("退出主面板"));
        assert!(desc_of("改动", "高危删除").contains("高危"));
        assert!(desc_of("改动", "中危移除").contains("中危"));
        for group in HelpPanel::default().groups {
            for (_, desc) in group.keys {
                assert!(!desc.contains("R 回退"));
            }
        }
    }
}
