//! 只处理当前可见帧的命中结果，所有业务动作回到原状态机。

use super::*;
use crate::tui::keymap::{Action, Context};
use crossterm::event::{MouseButton, MouseEventKind};
use tui_components::tree::TreeHitPart;
use crate::tui::search_bar::SearchTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Tree,
    Preview,
    FocusTree,
    Command(Action),
    MouseToggle,
    Close,
    CommitFiles,
    CommitEditor,
    Modal,
    SearchEdit(SearchTarget),
    SearchClear(SearchTarget),
}

#[derive(Default)]
pub(super) struct MouseFrame {
    context: Option<Context>,
    area: Rect,
    targets: Vec<(Rect, Target)>,
    last_tree_click: Option<TreeRowClick>,
    pub dialog: Option<Rect>,
}

struct TreeRowClick {
    path: String,
    column: u16,
    row: u16,
    at: Instant,
}

impl MouseFrame {
    pub fn begin(&mut self, context: Context, area: Rect) {
        if self.area != area
            || !self
                .context
                .is_some_and(|previous| same_layer(previous, context))
        {
            self.last_tree_click = None;
        }
        self.context = Some(context);
        self.area = area;
        self.targets.clear();
        self.dialog = None;
    }

    /// 只识别同一路径名称的短间隔双击；成功后消费记录，三连击不重复打开。
    pub fn tree_row_clicked(&mut self, path: &str, column: u16, row: u16, at: Instant) -> bool {
        let double = self.last_tree_click.take().is_some_and(|previous| {
            previous.path == path
                && previous.row == row
                && previous.column.abs_diff(column) <= 1
                && at
                    .checked_duration_since(previous.at)
                    .is_some_and(|elapsed| elapsed <= Duration::from_millis(400))
        });
        if !double {
            self.last_tree_click = Some(TreeRowClick {
                path: path.to_owned(),
                column,
                row,
                at,
            });
        }
        double
    }

    pub fn add(&mut self, area: Rect, target: Target) {
        let area = area.intersection(self.area);
        if !area.is_empty() {
            self.targets.push((area, target));
        }
    }

    fn hit(&self, context: Context, x: u16, y: u16) -> Option<Target> {
        if !self
            .context
            .is_some_and(|rendered| same_layer(rendered, context))
        {
            return None;
        }
        self.targets
            .iter()
            .rev()
            .find_map(|(area, target)| area.contains((x, y).into()).then_some(*target))
    }

    // 同一动作可同时出现在顶栏和状态栏，布局回归应明确检查所在行。
    #[cfg(test)]
    pub fn target_rect_on_row(&self, target: Target, row: u16) -> Option<Rect> {
        self.targets
            .iter()
            .rev()
            .find_map(|(area, candidate)| (*candidate == target && area.y == row).then_some(*area))
    }

    #[cfg(test)]
    pub fn target_rect(&self, target: Target) -> Option<Rect> {
        self.targets
            .iter()
            .rev()
            .find_map(|(area, candidate)| (*candidate == target).then_some(*area))
    }
}

fn same_layer(rendered: Context, current: Context) -> bool {
    rendered == current
        || matches!(
            (rendered, current),
            (
                Context::Browse | Context::Preview,
                Context::Browse | Context::Preview
            ) | (
                Context::Log | Context::LogDetails,
                Context::Log | Context::LogDetails
            )
        )
}

impl App {
    pub(super) fn clear_tree_click(&mut self) {
        self.mouse.last_tree_click = None;
    }

    pub fn invalidate_mouse_layout(&mut self) {
        self.clear_tree_click();
        self.mouse.context = None;
        self.drag = None;
    }

    pub(super) fn main_mouse_active(&self) -> bool {
        self.mode == Mode::Browse
            && !self.show_help
            && !self.show_notice
            && self.searching.is_none()
            && !self.local_preview_searching()
    }

    pub(super) fn main_hit(&mut self, area: Rect, target: Target) {
        if self.main_mouse_active() {
            self.mouse.add(area, target);
        }
    }

    /// 关闭按钮绘在边框上，Escape 的取消语义仍由各面板自己决定。
    pub(super) fn mouse_close(&mut self, f: &mut Frame, area: Rect) {
        if let Some(close) = theme::close_button(f, area) {
            self.mouse.add(close, Target::Close);
        }
    }

    pub(super) fn render_mouse_overlay(&mut self, f: &mut Frame) {
        let Some(dialog) = self.mouse.dialog else {
            self.search_mouse_hits();
            return;
        };
        self.mouse.add(dialog, Target::Modal);
        if !self.show_help && !self.show_notice {
            if self.mode == Mode::Diff {
                self.mouse.add(dialog, Target::Preview);
            } else if self.mode == Mode::Commit {
                if let Some(panel) = self.commit.as_ref() {
                    let layout = panel.mouse_layout();
                    self.mouse.add(layout.files, Target::CommitFiles);
                    self.mouse.add(layout.editor, Target::CommitEditor);
                    for &(rect, action) in &layout.commands {
                        self.mouse.add(rect, Target::Command(action));
                    }
                }
            }
        }
        self.search_mouse_hits();
        self.mouse_close(f, dialog);
    }

    pub(super) fn handle_pointer(&mut self, event: MouseEvent) -> crate::domain::Result<()> {
        let context = self.key_context();
        if !self
            .mouse
            .context
            .is_some_and(|rendered| same_layer(rendered, context))
        {
            self.clear_tree_click();
            self.drag = None;
            return Ok(());
        }
        if !self.show_help && !self.show_notice && self.mode == Mode::Log && self.log_dates.is_some() {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
                let action = if self.mouse.hit(context, event.column, event.row) == Some(Target::Close) {
                    crate::tui::panels::log_dates::DateAction::Cancel
                } else if let Some(panel) = self.log_dates.as_mut() {
                    panel.click(event.column, event.row)
                } else { return Ok(()); };
                self.apply_log_date_action(action);
            }
            return Ok(());
        }
        if matches!(event.kind, MouseEventKind::Up(MouseButton::Left)) {
            self.drag = None;
            return Ok(());
        }
        if matches!(
            event.kind,
            MouseEventKind::Moved | MouseEventKind::Drag(MouseButton::Left)
        ) {
            if matches!(event.kind, MouseEventKind::Drag(MouseButton::Left)) {
                self.clear_tree_click();
            }
            if let Some(bar) = self.drag {
                if matches!(event.kind, MouseEventKind::Drag(MouseButton::Left)) || !matches!(bar, DragBar::History(_)) {
                    self.drag_to(bar, event.column, event.row);
                }
            }
            return Ok(());
        }
        let Some(target) = self.mouse.hit(context, event.column, event.row) else {
            self.clear_tree_click();
            return Ok(());
        };
        if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.keymap.cancel_pending();
            self.drag = None;
            if target != Target::Tree {
                self.clear_tree_click();
            }
            match target {
                Target::SearchEdit(target) => self.edit_search(target)?,
                Target::SearchClear(target) => self.clear_search(target),
                Target::Tree => {
                    self.preview_focused = false;
                    if let Some(hit) = self.tree.hit_test(event.column, event.row) {
                        let changed = self.tree.selected().is_none_or(|node| node.rel != hit.path);
                        if changed || hit.part != TreeHitPart::Row {
                            self.clear_tree_click();
                        }
                        self.tree.select_path(&hit.path);
                        if changed && hit.part != TreeHitPart::Expand {
                            self.spawn_preview();
                        }
                        match hit.part {
                            TreeHitPart::Row => {
                                if self.mouse.tree_row_clicked(
                                    &hit.path,
                                    event.column,
                                    event.row,
                                    Instant::now(),
                                ) {
                                    self.dispatch_action(Action::PathHistory)?;
                                }
                            }
                            TreeHitPart::Check => self.dispatch_action(Action::Select)?,
                            TreeHitPart::Expand => self.dispatch_action(Action::Open)?,
                        }
                    } else {
                        self.clear_tree_click();
                    }
                }
                Target::Preview => {
                    if self.mode == Mode::Browse {
                        self.preview_focused = self.preview.is_some();
                    }
                    self.drag = self.hit_bar(event.column, event.row);
                }
                Target::FocusTree => self.preview_focused = false,
                Target::MouseToggle => self.toggle_mouse(),
                Target::Command(action) => {
                    if self.mode == Mode::Browse
                        && !matches!(action, Action::Help | Action::Notice | Action::Mouse)
                    {
                        self.preview_focused = false;
                    }
                    self.dispatch_action(action)?;
                }
                Target::Close => {
                    if self.show_help {
                        self.show_help = false;
                    } else {
                        self.handle_key_inner(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))?
                    }
                }
                Target::Modal if self.show_help => self.help_panel.click(event.column, event.row),
                Target::CommitEditor => {
                    if let Some(panel) = self.commit.as_mut() {
                        panel.click_editor(event.column, event.row);
                    }
                }
                Target::Modal if self.mode == Mode::Log && !self.show_help && !self.show_notice => {
                    if let Some(panel) = self.logpanel.as_mut() {
                        if !panel
                            .mouse_columns()
                            .iter()
                            .any(|rect| rect.contains((event.column, event.row).into()))
                        {
                            return Ok(());
                        }
                        if let Some(drag) = panel.begin_scroll_drag(event.column, event.row) {
                            self.drag = Some(DragBar::History(drag));
                        } else {
                            panel.mouse_focus(event.column, event.row, true);
                        }
                    }
                    self.spawn_log_detail();
                }
                Target::Modal
                    if self.mode == Mode::Conflict && !self.show_help && !self.show_notice =>
                {
                    if let Some(panel) = self.conflict.as_mut() {
                        panel.focus_at(event.column, event.row);
                    }
                }
                Target::CommitFiles | Target::Modal => {}
            }
            return Ok(());
        }
        self.clear_tree_click();
        let delta = match event.kind {
            MouseEventKind::ScrollUp => -3,
            MouseEventKind::ScrollDown => 3,
            MouseEventKind::ScrollLeft => -3,
            MouseEventKind::ScrollRight => 3,
            _ => return Ok(()),
        };
        let horizontal = matches!(
            event.kind,
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
        );
        match target {
            Target::Tree if !horizontal => {
                let mut changed = false;
                for _ in 0..3 {
                    changed |= if delta > 0 {
                        self.tree.move_down()
                    } else {
                        self.tree.move_up()
                    };
                }
                if changed {
                    self.spawn_preview();
                }
            }
            Target::Preview => {
                let panel = if self.mode == Mode::Diff {
                    self.diff.as_mut()
                } else {
                    self.preview.as_mut()
                };
                if let Some(panel) = panel {
                    if horizontal {
                        if delta > 0 {
                            panel.scroll_right(3);
                        } else {
                            panel.scroll_left(3);
                        }
                    } else if delta > 0 {
                        panel.scroll_down(3);
                    } else {
                        panel.scroll_up(3);
                    }
                }
            }
            Target::CommitFiles if !horizontal => {
                if let Some(panel) = self.commit.as_mut() {
                    for _ in 0..3 {
                        if delta > 0 {
                            panel.scroll_down();
                        } else {
                            panel.scroll_up();
                        }
                    }
                }
            }
            Target::CommitEditor if !horizontal => {
                if let Some(panel) = self.commit.as_mut() {
                    for _ in 0..3 {
                        panel.textarea_mut().input(KeyEvent::new(
                            if delta > 0 {
                                KeyCode::Down
                            } else {
                                KeyCode::Up
                            },
                            KeyModifiers::NONE,
                        ));
                    }
                }
            }
            Target::Modal if !horizontal => {
                if self.mode == Mode::Log && !self.show_help && !self.show_notice {
                    if let Some(panel) = self.logpanel.as_mut() {
                        if !panel
                            .mouse_columns()
                            .iter()
                            .any(|rect| rect.contains((event.column, event.row).into()))
                        {
                            return Ok(());
                        }
                        panel.mouse_focus(event.column, event.row, false);
                    }
                }
                self.scroll_modal(delta, event.column, event.row)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn scroll_modal(&mut self, delta: i32, x: u16, y: u16) -> crate::domain::Result<()> {
        if self.show_notice {
            if let Some(panel) = self.notice_panel.as_mut() {
                if delta > 0 {
                    panel.scroll_down(3);
                } else {
                    panel.scroll_up(3);
                }
            }
        } else if self.show_help {
            self.help_panel.scroll(delta as isize);
        } else {
            // 复合弹层只在真实阅读区接收滚轮，不能借道上下键改变旁边的列表或输入字段。
            match self.mode {
                Mode::Repo
                    if !self
                        .repo
                        .as_ref()
                        .is_some_and(|panel| panel.mouse_list().contains((x, y).into())) =>
                {
                    return Ok(())
                }
                Mode::Projects
                    if !self
                        .projects
                        .as_ref()
                        .is_some_and(|panel| panel.mouse_list().contains((x, y).into())) =>
                {
                    return Ok(())
                }
                Mode::Conflict => {
                    let Some(panel) = self.conflict.as_mut() else {
                        return Ok(());
                    };
                    let columns = panel.mouse_columns();
                    if panel.scroll_at(x, y, if delta > 0 { 3 } else { -3 }) {
                        return Ok(());
                    }
                    if !columns[0].contains((x, y).into()) {
                        return Ok(());
                    }
                }
                Mode::Log | Mode::Repo | Mode::Projects => {}
                _ => return Ok(()),
            }
            for _ in 0..3 {
                self.handle_key_inner(KeyEvent::new(
                    if delta > 0 {
                        KeyCode::Down
                    } else {
                        KeyCode::Up
                    },
                    KeyModifiers::NONE,
                ))?;
            }
        }
        Ok(())
    }
}
