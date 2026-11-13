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
        ];
        let show_labels = area.width >= 64;
        let labels: Vec<String> = entries
            .iter()
            .map(|(icon, title, action)| {
                if *action == Action::Help || !show_labels {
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
        let context = if self.preview_focused {
            Context::Preview
        } else {
            Context::Browse
        };
        let project_key = self.short_key(Action::ProjectSwitch.id(), context);
        if self.main_mouse_active() {
            let label = if project_key == "未绑定" {
                " 项目 · 点击切换 ".into()
            } else {
                format!(" 项目 · {project_key} ")
            };
            self.mouse.navigation_hint(project, label);
        }
        let mut x = area.right() - tools_width;
        for ((_, title, action), label) in entries.into_iter().zip(labels) {
            let width = (theme::display_width(&label) as u16).min(area.right().saturating_sub(x));
            let button = Rect::new(x, area.y, width, area.height);
            f.render_widget(Paragraph::new(label).style(theme::Theme::dim()), button);
            self.main_hit(button, Target::Command(action));
            if self.main_mouse_active() {
                let key = self.short_key(action.id(), context);
                let hint = if key == "未绑定" {
                    format!(" {title} · 点击打开 ")
                } else {
                    format!(" {title} · {key} ")
                };
                self.mouse.navigation_hint(button, hint);
            }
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
        let notice = self.short_key("global.notice", Context::Browse);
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
            Span::styled(format!("│ {notice} 通知 "), theme::Theme::dim()),
        ];
        let key = self.short_key("browse.mouse", Context::Browse);
        let mouse_label = if self.mouse_on {
            " 鼠标 开 · 点击关闭 ".to_owned()
        } else if key == "未绑定" {
            " 鼠标 关 · 配置开启 ".to_owned()
        } else {
            format!(" 鼠标 关 · {key} 开启 ")
        };
        let mouse_width = theme::display_width(&mouse_label).min(area.width as usize) as u16;
        let control = Rect::new(area.right() - mouse_width, area.y, mouse_width, area.height);
        let quit = self.short_key("navigation.close", Context::Browse);
        let quit_label = if quit == "未绑定" {
            String::new()
        } else {
            format!(" {quit} 退出 ")
        };
        let quit_width = theme::display_width(&quit_label)
            .min(area.width.saturating_sub(mouse_width) as usize) as u16;
        let quit_area = Rect::new(control.x - quit_width, area.y, quit_width, area.height);
        let mut available = quit_area.x.saturating_sub(area.x);
        let mut actions = Vec::new();
        for (action, icon, title) in [
            (Action::OpenCommit, icons::COMMIT, "提交"),
            (Action::PersonalOpen, icons::HISTORY, "本人说明"),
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
        f.render_widget(
            Paragraph::new(mouse_label).style(theme::Theme::keycap()),
            control,
        );
        self.main_hit(control, Target::MouseToggle);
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
