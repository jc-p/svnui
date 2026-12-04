//! 当前文件的预览身份、两种视图和轻量阅读状态；不缓存其他文件正文。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::*;
use crate::tui::panels::preview::ReadingState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalView {
    Changes,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl FileStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            changed: {
                use std::os::unix::fs::MetadataExt;
                (metadata.ctime(), metadata.ctime_nsec())
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    file: Option<FileStamp>,
    database: Option<FileStamp>,
    sign: char,
    context: usize,
}

pub(super) struct PreviewSession {
    path: PathBuf,
    view: LocalView,
    shown_view: LocalView,
    fingerprint: Fingerprint,
    changes: Option<ReadingState>,
    file: Option<ReadingState>,
    loading: bool,
}

impl PreviewSession {
    fn reading(&self) -> Option<&ReadingState> {
        match self.view {
            LocalView::Changes => self.changes.as_ref(),
            LocalView::File => self.file.as_ref(),
        }
    }
}

impl App {
    fn local_panel(&self) -> Option<&PreviewPanel> {
        if self.local_preview_fullscreen {
            self.diff.as_ref()
        } else {
            self.preview.as_ref()
        }
    }

    pub(super) fn local_preview_searching(&self) -> bool {
        match self.mode {
            Mode::Browse if self.preview_focused => self.preview.as_ref(),
            Mode::Diff => self.diff.as_ref(),
            _ => None,
        }
        .is_some_and(PreviewPanel::is_searching)
    }

    /// v 仅切换本地文本的两种读法，历史 diff 和图片继续使用原有行为。
    pub(super) fn toggle_local_preview(&mut self) {
        let Some(session) = self.preview_session.as_ref() else {
            return;
        };
        if session.loading {
            return;
        }
        let Some(panel) = self.local_panel() else {
            return;
        };
        if panel.kind() != PreviewKind::Diff && session.view != LocalView::File {
            return;
        }
        let state = panel.reading_state();
        let session = self.preview_session.as_mut().unwrap();
        match session.view {
            LocalView::Changes => {
                session.changes = Some(state);
                session.view = LocalView::File;
            }
            LocalView::File => {
                session.file = Some(state);
                session.view = LocalView::Changes;
            }
        }
        // 在目标视图加载完成前保留原画面，但不把它记为目标视图的位置。
        self.request_preview(true, false);
    }

    pub(super) fn spawn_preview(&mut self) {
        // 在途扫描也可能返回；输入框仍由读者持有，确认/取消后再更新正文。
        if self.local_preview_searching() {
            self.preview_refresh_pending = true;
            return;
        }
        let force = std::mem::take(&mut self.preview_refresh_pending);
        self.request_preview(force, true);
    }

    fn request_preview(&mut self, force: bool, remember: bool) {
        let Some(node) = self.tree.selected().cloned() else {
            self.preview_gen = self.preview_gen.wrapping_add(1);
            self.preview_worker.cancel();
            self.preview_session = None;
            self.preview = None;
            return;
        };
        let fingerprint = Fingerprint {
            file: FileStamp::read(&node.abs),
            // 外部 commit/update/revert 可只改变 BASE；不能只比较文件状态字母。
            database: FileStamp::read(&self.root.join(".svn/wc.db")),
            sign: node.sign,
            context: self.cfg.preview.context_lines,
        };
        let same_path = self
            .preview_session
            .as_ref()
            .is_some_and(|s| s.path == node.abs);
        if !force
            && same_path
            && self
                .preview_session
                .as_ref()
                .is_some_and(|s| s.fingerprint == fingerprint)
            && (self.local_panel().is_some()
                || self.preview_session.as_ref().is_some_and(|s| s.loading))
        {
            return;
        }
        if remember && same_path {
            if let Some(state) = self.local_panel().map(PreviewPanel::reading_state) {
                let session = self.preview_session.as_mut().unwrap();
                match session.shown_view {
                    LocalView::Changes => session.changes = Some(state),
                    LocalView::File => session.file = Some(state),
                }
            }
        }
        if !same_path {
            self.preview = None;
            self.preview_session = Some(PreviewSession {
                path: node.abs.clone(),
                view: LocalView::Changes,
                shown_view: LocalView::Changes,
                fingerprint: fingerprint.clone(),
                changes: None,
                file: None,
                loading: false,
            });
        }
        let session = self.preview_session.as_mut().unwrap();
        session.fingerprint = fingerprint;
        session.loading = true;
        let view = session.view;
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.preview_worker.cancel();
        if node.is_dir {
            self.preview_session = None;
            self.preview = Some(PreviewPanel::notice(
                format!("{}/", node.rel),
                format!(
                    "目录 · {} 个子项 · 汇总状态 {} · 按 Enter 展开",
                    node.children.len(),
                    if node.sign == ' ' {
                        "无改动".to_string()
                    } else {
                        node.sign.to_string()
                    }
                ),
            ));
            return;
        }
        let gen = self.preview_gen;
        let abs = node.abs.clone();
        let name = pretty_path(&node.rel, &self.root, 60);
        let root_str = self.root.to_string_lossy().to_string();
        let svn = self.svn.clone();
        let picker = self.image_picker.clone();
        let context = self.cfg.preview.context_lines;
        self.preview_worker.submit(gen, move |cancel| {
            if cancel.is_cancelled() {
                return None;
            }
            let content = match file_preview::load(&abs) {
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && matches!(node.sign, 'D' | '!') =>
                {
                    if view == LocalView::File {
                        return Some(PreviewPanel::notice(
                            name,
                            "工作副本中已无此文件；按 v 返回本地改动",
                        ));
                    }
                    Ok(FileContent::Text(String::new()))
                }
                result => result,
            };
            if cancel.is_cancelled() {
                return None;
            }
            let panel = match content {
                Ok(FileContent::Disabled(reason)) => PreviewPanel::notice(name, reason),
                Ok(FileContent::Image { pixels, bytes }) => {
                    PreviewPanel::image(name, pixels, bytes, &picker)
                }
                Ok(FileContent::Document(text)) => PreviewPanel::file(name, &text),
                Ok(FileContent::Text(text)) if node.sign == '?' => PreviewPanel::file_at_path(
                    format!("{name} · 文件内容（工作副本）"),
                    &text,
                    &abs,
                )
                .with_banner("未纳管 · 按 a 添加当前项，或 A 批量添加后才有 diff"),
                Ok(FileContent::Text(text))
                    if view == LocalView::File || matches!(node.sign, ' ' | '\0') =>
                {
                    PreviewPanel::file_at_path(
                        format!("{name} · 文件内容（工作副本）"),
                        &text,
                        &abs,
                    )
                }
                Ok(FileContent::Text(_)) => {
                    match svn.diff_preview_ctx(&[abs], Some(context), cancel) {
                        Ok(out) => PreviewPanel::diff_with_limits(
                            format!("{name} · 本地改动（BASE → 工作副本）"),
                            &shorten_paths(&out.output.stdout, &root_str),
                            out.stdout_truncated,
                            out.stderr_truncated,
                        ),
                        Err(crate::domain::Error::Cancelled) => return None,
                        Err(e) => PreviewPanel::notice(name, format!("diff 失败：{e}")),
                    }
                }
                Err(e) => PreviewPanel::notice(name, format!("读取失败：{e}")),
            };
            if cancel.is_cancelled() {
                None
            } else {
                Some(panel)
            }
        });
    }

    pub(super) fn apply_preview(&mut self, generation: u64, mut panel: PreviewPanel) {
        if generation == self.preview_gen && !self.should_quit {
            if self.local_preview_searching() {
                if let Some(session) = self.preview_session.as_mut() {
                    session.loading = false;
                }
                self.preview_refresh_pending = true;
                return;
            }
            // 旧画面在加载期间仍可阅读；保存它实际所属视图的最新状态，
            // 再恢复目标视图，避免滚动回跳或把 diff 搜索写入全文状态。
            let live_state = self.local_panel().map(PreviewPanel::reading_state);
            if let Some(session) = self.preview_session.as_mut() {
                session.loading = false;
                if let Some(state) = live_state {
                    match session.shown_view {
                        LocalView::Changes => session.changes = Some(state),
                        LocalView::File => session.file = Some(state),
                    }
                }
                if let Some(state) = session.reading() {
                    panel.restore_reading_state(state);
                }
                session.shown_view = session.view;
            }
            if self.local_preview_fullscreen && self.mode == Mode::Diff {
                self.diff = Some(panel);
            } else {
                self.preview = Some(panel);
            }
        }
    }
}
