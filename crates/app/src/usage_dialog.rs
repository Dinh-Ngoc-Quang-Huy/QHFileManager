//! QHFileManager: what takes the room in a folder (like WizTree or TreeSize). Right-click a
//! folder › "Disk usage…": its folders and files, the biggest first, each with a bar as long as
//! its share. Folder sizes are summed on a background thread and fill in as they come; a click on
//! a folder goes into it, Up goes back, and "Open here" shows the folder in the pane.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, Window, actions,
    div, prelude::*, px,
};
use rust_i18n::t;

use crate::theme;

actions!(usage_dialog, [UsageCancel]);

const CONTEXT: &str = "UsageDialog";

/// Rows drawn at most; the rest are summed in one line.
const SHOWN: usize = 300;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", UsageCancel, Some(CONTEXT))]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UsageEvent {
    /// Show this folder in the pane.
    Open(PathBuf),
    Closed,
}

/// One item of the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsageRow {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    /// `None` while a folder is still being summed.
    pub(crate) bytes: Option<u64>,
}

/// The items of `dir`: files with their sizes, folders to be summed. Links are left out (their
/// room is elsewhere).
fn list(dir: &Path) -> Vec<UsageRow> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            if kind.is_symlink() {
                return None;
            }
            let is_dir = kind.is_dir();
            let bytes = if is_dir {
                None
            } else {
                Some(entry.metadata().map_or(0, |m| m.len()))
            };
            Some(UsageRow {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path(),
                is_dir,
                bytes,
            })
        })
        .collect()
}

/// Biggest first; folders not summed yet last, by name.
pub(crate) fn sort_rows(rows: &mut [UsageRow]) {
    rows.sort_by(|a, b| match (a.bytes, b.bytes) {
        (Some(x), Some(y)) => y.cmp(&x).then_with(|| a.name.cmp(&b.name)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
}

pub(crate) struct UsageDialog {
    /// Where the dialog started; Up stops here.
    root: PathBuf,
    dir: PathBuf,
    rows: Vec<UsageRow>,
    /// Stops the summing of the folder left.
    cancel: Arc<AtomicBool>,
    leaving: bool,
    focus: FocusHandle,
}

impl EventEmitter<UsageEvent> for UsageDialog {}

impl Focusable for UsageDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl UsageDialog {
    pub(crate) fn new(dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            root: dir.clone(),
            dir: dir.clone(),
            rows: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            leaving: false,
            focus,
        };
        this.load(dir, cx);
        this
    }

    /// Shows `dir`: lists it at once, then sums its folders one by one in the background.
    fn load(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.dir.clone_from(&dir);
        self.rows = list(&dir);
        sort_rows(&mut self.rows);
        let folders: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|r| r.is_dir)
            .map(|r| r.path.clone())
            .collect();
        cx.notify();
        if folders.is_empty() {
            return;
        }
        let (tx, rx) = flume::unbounded();
        crate::explorer::spawn_thread("disk-usage", move || {
            let fs = arke_core::RealFs;
            for path in folders {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let bytes = arke_core::dirsize::dir_size(&fs, &path, &cancel).map(|s| s.bytes);
                if tx.send((path, bytes.unwrap_or(0))).is_err() {
                    return;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok((path, bytes)) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    if let Some(row) = this.rows.iter_mut().find(|r| r.path == path) {
                        row.bytes = Some(bytes);
                        sort_rows(&mut this.rows);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.dir == self.root {
            return;
        }
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.load(parent, cx);
        }
    }

    fn close(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        self.cancel.store(true, Ordering::Relaxed);
        cx.emit(if open {
            UsageEvent::Open(self.dir.clone())
        } else {
            UsageEvent::Closed
        });
    }
}

impl Drop for UsageDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Render for UsageDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "The folder's line, its list of bars and the total, top to bottom"
    )]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, Dialog, DialogButtons, DialogWidth};
        let total: u64 = self.rows.iter().filter_map(|r| r.bytes).sum();
        let pending = self.rows.iter().filter(|r| r.bytes.is_none()).count();
        let biggest = self
            .rows
            .iter()
            .filter_map(|r| r.bytes)
            .max()
            .unwrap_or(0)
            .max(1);
        let at_root = self.dir == self.root;

        let header = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                Button::new("usage-up", t!("usage.up").into_owned())
                    .disabled(at_root)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.up(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(self.dir.display().to_string()),
            );

        let list = div()
            .id("usage-list")
            .h(px(340.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .py(theme::s_4())
            .children(self.rows.iter().take(SHOWN).enumerate().map(|(ix, row)| {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "A bar's length: a share, not an amount"
                )]
                let share = row.bytes.map_or(0., |b| b as f32 / biggest as f32);
                #[expect(clippy::cast_precision_loss, reason = "A percentage shown")]
                let percent = row
                    .bytes
                    .filter(|_| total > 0)
                    .map(|b| b as f64 * 100. / total as f64);
                let size = row.bytes.map_or_else(
                    || t!("usage.counting").into_owned(),
                    arke_core::format::format_size,
                );
                let icon = if row.is_dir {
                    crate::assets::Icon::Folder
                } else {
                    crate::assets::Icon::PageLine
                };
                let path = row.path.clone();
                let is_dir = row.is_dir;
                div()
                    .id(("usage-row", ix))
                    .px(theme::s_8())
                    .py(theme::s_2())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .rounded(theme::r_4())
                    .text_size(theme::fs_12())
                    .when(is_dir, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(theme::wash()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.load(path.clone(), cx);
                            }))
                    })
                    .child(
                        gpui::svg()
                            .path(icon.path())
                            .size(theme::s_16())
                            .flex_none()
                            .text_color(if is_dir {
                                theme::signal()
                            } else {
                                theme::text_subtle()
                            }),
                    )
                    .child(
                        div()
                            .w(px(220.))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(10.))
                            .rounded(theme::r_4())
                            .bg(theme::wash())
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(share.clamp(0., 1.)))
                                    .rounded(theme::r_4())
                                    .bg(if is_dir {
                                        theme::signal()
                                    } else {
                                        theme::text_disabled()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .flex_none()
                            .text_right()
                            .text_color(theme::text_subtle())
                            .child(percent.map_or_default(|p| format!("{p:.1}%"))),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .flex_none()
                            .text_right()
                            .text_color(theme::text_muted())
                            .child(size),
                    )
            }))
            .when(self.rows.len() > SHOWN, |d| {
                d.child(
                    div()
                        .px(theme::s_8())
                        .py(theme::s_4())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(t!("usage.more", count = self.rows.len() - SHOWN).into_owned()),
                )
            })
            .when(self.rows.is_empty(), |d| {
                d.child(
                    div()
                        .p(theme::s_16())
                        .text_color(theme::text_subtle())
                        .child(t!("usage.empty").into_owned()),
                )
            });

        let summary = if pending > 0 {
            t!(
                "usage.total_counting",
                size = arke_core::format::format_size(total),
                count = pending
            )
        } else {
            t!("usage.total", size = arke_core::format::format_size(total))
        };

        Dialog::new("usage", t!("usage.title").into_owned())
            .width(DialogWidth::Form)
            .leaving(self.leaving.then(|| "usage-leave".into()))
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|this, _: &UsageCancel, _, cx| this.close(false, cx)))
            .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.close(false, cx)))
            .child(header)
            .child(list)
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(summary.into_owned()),
            )
            .buttons(DialogButtons::new(
                Button::new("usage-close", t!("usage.close").into_owned())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(false, cx))),
                Button::new("usage-open", t!("usage.open").into_owned())
                    .variant(crate::components::ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(true, cx))),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, bytes: Option<u64>) -> UsageRow {
        UsageRow {
            name: name.into(),
            path: PathBuf::from(name),
            is_dir: bytes.is_none(),
            bytes,
        }
    }

    #[test]
    fn the_biggest_come_first_and_folders_still_counting_last() {
        let mut rows = vec![
            row("b", None),
            row("small", Some(10)),
            row("a", None),
            row("big", Some(900)),
        ];
        sort_rows(&mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["big", "small", "a", "b"]);
    }

    #[test]
    fn a_folder_lists_its_files_with_their_sizes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.bin"), vec![0u8; 1234]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let mut rows = list(dir.path());
        sort_rows(&mut rows);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "x.bin");
        assert_eq!(rows[0].bytes, Some(1234));
        assert!(rows[1].is_dir && rows[1].bytes.is_none());
    }
}
