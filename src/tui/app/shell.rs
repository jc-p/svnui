//! 工作台外壳：只组织已有动作和真实状态，不引入第二套导航或提交状态机。

use super::mouse::Target;
use super::*;
use crate::tui::icons;
use crate::tui::keymap::{Action, Context};

const WIDE_COLUMNS: u16 = 160;

#[derive(Debug)]
pub(super) struct Workbench {
    pub tree: Rect,
    pub preview: Option<Rect>,
    pub compact: bool,
}

impl Workbench {
    pub fn new(area: Rect) -> Self {
        if area.width < 80 && area.height >= 8 {
            // 单栏复用整块区域，实际绘制由当前焦点决定；两份内容不同时叠画。
            Self {
                tree: area,
                preview: Some(area),
                compact: true,
            }
        } else {
            let (tree, preview) = body_regions(area);
            Self {
                tree,
                preview,
                compact: false,
            }
        }
    }
}

impl App {
    fn short_key(&self, action: &str, context: Context) -> String {
        self.keymap
            .label_in(action, context)
            .split(" / ")
            .next()
            .unwrap_or("未绑定")
            .to_owned()
    }

    /// 项目上下文与工具共用顶栏；入口只打开已有面板，不表达页面选中态。
    pub(super) fn render_workbench_tools(&mut self, f: &mut Frame, area: Rect) -> Rect {
        let entries = [
            (icons::HISTORY, "历史", Action::RepositoryHistory),
            (icons::REPOSITORY, "远端", Action::RepositoryBrowse),
            (icons::BRANCH, "分支", Action::WorkflowOpen),
            (icons::HELP, "帮助", Action::Help),
            (
                if self.mouse_on {
                    icons::MOUSE
                } else {
                    icons::MOUSE_OFF
                },
                "鼠标",
                Action::Mouse,
            ),
        ];
        let show_labels = area.width >= 64;
        let labels: Vec<String> = entries
            .iter()
            .map(|(icon, title, action)| {
                if !show_labels || *action == Action::Mouse {
                    format!(" {icon} ")
                } else {
                    format!(" {icon} {title} ")
                }
            })
            .collect();
        let tools_width = labels
            .iter()
            .map(|label| theme::display_width(label))
            .sum::<usize>()
            .min(area.width as usize) as u16;
        let project_name = self
            .svn
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("工作副本");
        let desired = theme::display_width(project_name).saturating_add(6);
        let project_width = desired
            .min((area.width as usize / 4).clamp(8, 28))
            .min(area.width.saturating_sub(tools_width) as usize)
            as u16;
        let project = Rect::new(area.x, area.y, project_width, area.height);
        let name = theme::fit(project_name, project_width.saturating_sub(6) as usize);
        f.render_widget(
            Paragraph::new(format!(" {} {name} ▾ ", icons::PROJECTS)).style(theme::Theme::title()),
            project,
        );
        self.main_hit(project, Target::Command(Action::ProjectSwitch));
        let mut x = area.right() - tools_width;
        for ((_, _, action), label) in entries.into_iter().zip(labels) {
            let width = (theme::display_width(&label) as u16).min(area.right().saturating_sub(x));
            let button = Rect::new(x, area.y, width, area.height);
            let style = if action == Action::Mouse && self.mouse_on {
                theme::Theme::info()
            } else {
                theme::Theme::dim()
            };
            f.render_widget(Paragraph::new(label).style(style), button);
            let target = if action == Action::Mouse {
                Target::MouseToggle
            } else {
                Target::Command(action)
            };
            self.main_hit(button, target);
            x += width;
        }
        Rect::new(
            project.right(),
            area.y,
            (area.right() - tools_width).saturating_sub(project.right()),
            area.height,
        )
    }

    pub(super) fn render_status(&mut self, f: &mut Frame, area: Rect) {
        let focused = if self.preview_focused {
            "预览"
        } else {
            "文件树"
        };
        let workspace = self.short_key("browse.projects", Context::Browse);
        let workspace = if workspace == "未绑定" {
            "查看工作区".to_owned()
        } else {
            format!("{workspace} 查看工作区")
        };
        let spans = vec![
            Span::styled(
                format!(" svnui {} ", env!("CARGO_PKG_VERSION")),
                theme::Theme::dim(),
            ),
            Span::styled(format!(" │ ● {focused} "), theme::Theme::info()),
            Span::styled(
                format!(
                    "│ {} 项改动 / {} 已选 ",
                    self.items.len(),
                    self.tree.checked_count()
                ),
                theme::Theme::text(),
            ),
            Span::styled(format!("│ {workspace} "), theme::Theme::dim()),
        ];
        let quit = self.short_key("navigation.close", Context::Browse);
        let quit_label = if quit == "未绑定" {
            String::new()
        } else {
            format!(" {quit} 退出 ")
        };
        let quit_width = theme::display_width(&quit_label).min(area.width as usize) as u16;
        let quit_area = Rect::new(area.right() - quit_width, area.y, quit_width, area.height);
        let mut available = quit_area.x.saturating_sub(area.x);
        let mut actions = Vec::new();
        for (action, icon, title) in [
            (Action::OpenCommit, icons::COMMIT, "提交"),
            (Action::PersonalOpen, icons::HISTORY, "提交信息历史"),
        ] {
            if action == Action::PersonalOpen && area.width < WIDE_COLUMNS {
                continue;
            }
            let context = if self.preview_focused {
                Context::Preview
            } else {
                Context::Browse
            };
            let key = self.short_key(action.id(), context);
            let key = if key == "未绑定" {
                String::new()
            } else {
                format!("{key} ")
            };
            let draft = action == Action::OpenCommit
                && self
                    .commit_drafts
                    .get(&self.svn.root)
                    .is_some_and(|text| !text.trim().is_empty());
            let label = format!(
                " {icon} {key}{title}{} ",
                if draft { " · 草稿" } else { "" }
            );
            let width = theme::display_width(&label) as u16;
            if width > available {
                continue;
            }
            available -= width;
            actions.push((
                Rect::new(area.x + available, area.y, width, area.height),
                label,
                action,
            ));
        }
        f.render_widget(
            Paragraph::new(Line::from(truncate_spans(&spans, available as usize)))
                .style(theme::Theme::status_bar()),
            area,
        );
        f.render_widget(
            Paragraph::new(quit_label).style(theme::Theme::status_bar().patch(theme::Theme::dim())),
            quit_area,
        );
        // 提示完整可见时才登记点击区域，避免窄屏裁切后命中相邻操作。
        let workspace_start = spans[..3].iter().map(Span::width).sum::<usize>();
        let workspace_width = spans[3].width();
        if workspace_start + workspace_width <= available as usize {
            self.main_hit(
                Rect::new(
                    area.x + workspace_start as u16,
                    area.y,
                    workspace_width as u16,
                    area.height,
                ),
                Target::Command(Action::ProjectSwitch),
            );
        }
        for (button, label, action) in actions {
            f.render_widget(Paragraph::new(label).style(theme::Theme::keycap()), button);
            self.main_hit(button, Target::Command(action));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_workbench_reserves_real_reading_space_and_has_no_overlaps() {
        let area = Rect::new(3, 4, 160, 28);
        let layout = Workbench::new(area);
        assert!(layout.preview.unwrap().width >= 115);
        assert_eq!(layout.tree.x, area.x);
        assert_eq!(layout.preview.unwrap().right(), area.right());
        let regions = [layout.tree, layout.preview.unwrap()];
        for (index, region) in regions.iter().enumerate() {
            assert_eq!(region.intersection(area), *region);
            for other in &regions[index + 1..] {
                assert!(region.intersection(*other).is_empty());
            }
        }
    }

    #[test]
    fn resize_keeps_the_workbench_inside_the_terminal() {
        for width in [1, 24, 40, 79, 80, 110, 159, 160, 200] {
            for height in [1, 7, 8, 17, 18, 40] {
                let area = Rect::new(2, 3, width, height);
                let layout = Workbench::new(area);
                assert_eq!(layout.tree.intersection(area), layout.tree);
                for region in [layout.preview].into_iter().flatten() {
                    assert_eq!(region.intersection(area), region);
                }
            }
        }
    }
}
