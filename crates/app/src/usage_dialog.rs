//! QHFileManager: what takes the room in a folder, like TreeSize. Right-click a folder › "Disk
//! usage…". Two views: its folders and files, the biggest (or smallest) first, each with a bar as
//! long as its share, where a click on a folder goes into it; and every file under it, the
//! heaviest or the lightest. Sizes are summed on a background thread and fill in as they come.
//! Tick items to send them to the Recycle Bin (through the pane, so Ctrl+Z brings them back) or
//! to show where one is.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, Window,
    actions, div, prelude::*, px,
};
use rust_i18n::t;

use crate::theme;

actions!(usage_dialog, [UsageCancel]);

const CONTEXT: &str = "UsageDialog";

/// Rows drawn at most; the rest are summed in one line.
const SHOWN: usize = 300;
/// Files kept for the "Files" view, at each end.
const KEPT: usize = 300;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", UsageCancel, Some(CONTEXT))]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UsageEvent {
    /// Show this folder in the pane.
    Open(PathBuf),
    /// Send these to the Recycle Bin; the dialog stays.
    Delete(Vec<PathBuf>),
    Closed,
}

/// One item of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsageRow {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    /// `None` while a folder is still being summed.
    pub(crate) bytes: Option<u64>,
    /// Files in a folder, once summed.
    pub(crate) files: Option<u64>,
}

/// Which list is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    /// The folder's own items.
    Folder,
    /// Every file under the starting folder.
    Files,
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
                files: None,
            })
        })
        .collect()
}

/// Biggest first (or smallest first); folders not summed yet last, by name.
pub(crate) fn sort_rows(rows: &mut [UsageRow], smallest: bool) {
    rows.sort_by(|a, b| match (a.bytes, b.bytes) {
        (Some(x), Some(y)) => {
            let by_size = if smallest { x.cmp(&y) } else { y.cmp(&x) };
            by_size.then_with(|| a.name.cmp(&b.name))
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
    });
}

/// Every file under `root`: the `KEPT` biggest, the `KEPT` smallest, how many and how much in
/// all. Links are not followed. `None` when stopped.
struct Scan {
    biggest: Vec<(u64, PathBuf)>,
    smallest: Vec<(u64, PathBuf)>,
    files: u64,
    bytes: u64,
}

fn scan(root: &Path, cancel: &AtomicBool, progress: &dyn Fn(u64)) -> Option<Scan> {
    let mut big: BinaryHeap<Reverse<(u64, PathBuf)>> = BinaryHeap::new();
    let mut small: BinaryHeap<(u64, PathBuf)> = BinaryHeap::new();
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
                continue;
            }
            let len = entry.metadata().map_or(0, |m| m.len());
            files += 1;
            bytes += len;
            if files % 5000 == 0 {
                progress(files);
            }
            if big.len() < KEPT || big.peek().is_some_and(|Reverse((b, _))| len > *b) {
                big.push(Reverse((len, entry.path())));
                if big.len() > KEPT {
                    big.pop();
                }
            }
            if small.len() < KEPT || small.peek().is_some_and(|(b, _)| len < *b) {
                small.push((len, entry.path()));
                if small.len() > KEPT {
                    small.pop();
                }
            }
        }
    }
    let mut biggest: Vec<(u64, PathBuf)> = big.into_iter().map(|Reverse(f)| f).collect();
    biggest.sort_by_key(|f| Reverse(f.0));
    let mut smallest = small.into_vec();
    smallest.sort_by_key(|f| f.0);
    Some(Scan {
        biggest,
        smallest,
        files,
        bytes,
    })
}

fn file_rows(files: &[(u64, PathBuf)]) -> Vec<UsageRow> {
    files
        .iter()
        .map(|(bytes, path)| UsageRow {
            name: path
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned()),
            path: path.clone(),
            is_dir: false,
            bytes: Some(*bytes),
            files: None,
        })
        .collect()
}

pub(crate) struct UsageDialog {
    /// Where the dialog started; Up stops here.
    root: PathBuf,
    dir: PathBuf,
    rows: Vec<UsageRow>,
    view: View,
    /// Smallest first.
    smallest: bool,
    /// The files scan of `root`, once done.
    scanned: Option<Scan>,
    /// Files counted so far by the scan.
    scanning: Option<u64>,
    selected: HashSet<PathBuf>,
    /// Stops the summing of the folder left.
    cancel: Arc<AtomicBool>,
    /// Stops the files scan.
    scan_cancel: Arc<AtomicBool>,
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
            view: View::Folder,
            smallest: false,
            scanned: None,
            scanning: None,
            selected: HashSet::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            scan_cancel: Arc::new(AtomicBool::new(false)),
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
        self.view = View::Folder;
        self.selected.clear();
        self.rows = list(&dir);
        sort_rows(&mut self.rows, self.smallest);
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
                let size = arke_core::dirsize::dir_size(&fs, &path, &cancel);
                let (bytes, files) = size.map_or((0, 0), |s| (s.bytes, s.files));
                if tx.send((path, bytes, files)).is_err() {
                    return;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok((path, bytes, files)) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    if this.view != View::Folder {
                        return;
                    }
                    if let Some(row) = this.rows.iter_mut().find(|r| r.path == path) {
                        row.bytes = Some(bytes);
                        row.files = Some(files);
                        sort_rows(&mut this.rows, this.smallest);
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

    /// Shows every file under the starting folder; scans it the first time.
    fn show_files(&mut self, cx: &mut Context<Self>) {
        self.view = View::Files;
        self.selected.clear();
        self.cancel.store(true, Ordering::Relaxed);
        if self.scanned.is_some() {
            self.fill_files();
            cx.notify();
            return;
        }
        self.rows.clear();
        if self.scanning.is_some() {
            cx.notify();
            return;
        }
        self.scanning = Some(0);
        let cancel = Arc::clone(&self.scan_cancel);
        let root = self.root.clone();
        let (tx, rx) = flume::unbounded();
        crate::explorer::spawn_thread("disk-usage-files", move || {
            let progress_tx = tx.clone();
            let done = scan(&root, &cancel, &|n| {
                let _ = progress_tx.send(Err(n));
            });
            if let Some(done) = done {
                let _ = tx.send(Ok(done));
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    match message {
                        Err(count) => this.scanning = Some(count),
                        Ok(done) => {
                            this.scanning = None;
                            this.scanned = Some(done);
                            if this.view == View::Files {
                                this.fill_files();
                            }
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn fill_files(&mut self) {
        if let Some(scan) = &self.scanned {
            self.rows = file_rows(if self.smallest {
                &scan.smallest
            } else {
                &scan.biggest
            });
        }
    }

    fn set_smallest(&mut self, smallest: bool, cx: &mut Context<Self>) {
        self.smallest = smallest;
        match self.view {
            View::Folder => sort_rows(&mut self.rows, smallest),
            View::Files => self.fill_files(),
        }
        cx.notify();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.view == View::Files {
            let dir = self.dir.clone();
            self.load(dir, cx);
            return;
        }
        if self.dir == self.root {
            return;
        }
        if let Some(parent) = self.dir.parent().map(Path::to_path_buf) {
            self.load(parent, cx);
        }
    }

    /// Sends the ticked items to the Recycle Bin and takes them off the list.
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() || self.leaving {
            return;
        }
        let paths: Vec<PathBuf> = self
            .rows
            .iter()
            .filter(|r| self.selected.contains(&r.path))
            .map(|r| r.path.clone())
            .collect();
        let gone: HashSet<PathBuf> = paths.iter().cloned().collect();
        self.rows.retain(|r| !gone.contains(&r.path));
        if let Some(scan) = &mut self.scanned {
            scan.biggest.retain(|(_, p)| !gone.contains(p));
            scan.smallest.retain(|(_, p)| !gone.contains(p));
        }
        // A folder's files are inside the scan too: scan again next time.
        if gone.iter().any(|p| p.is_dir()) {
            self.scanned = None;
        }
        self.selected.clear();
        cx.emit(UsageEvent::Delete(paths));
        cx.notify();
    }

    /// Shows the folder of the first ticked item, or the folder being looked at.
    fn close(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        self.cancel.store(true, Ordering::Relaxed);
        self.scan_cancel.store(true, Ordering::Relaxed);
        let target = self
            .rows
            .iter()
            .find(|r| self.selected.contains(&r.path))
            .and_then(|r| {
                if r.is_dir && self.view == View::Folder {
                    Some(r.path.clone())
                } else {
                    r.path.parent().map(Path::to_path_buf)
                }
            })
            .unwrap_or_else(|| self.dir.clone());
        cx.emit(if open {
            UsageEvent::Open(target)
        } else {
            UsageEvent::Closed
        });
    }

    fn toggle(&mut self, path: PathBuf, on: bool, cx: &mut Context<Self>) {
        if on {
            self.selected.insert(path);
        } else {
            self.selected.remove(&path);
        }
        cx.notify();
    }

    /// The view switch and the order switch.
    fn switches(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::components::{Segmented, segment};
        let seg = |id: &'static str,
                   text: String,
                   on: bool,
                   cx: &mut Context<Self>,
                   act: fn(&mut Self, &mut Context<Self>)| {
            segment(
                div()
                    .id(id)
                    .h(theme::h_ctl_sm())
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .text_size(theme::fs_12())
                    .cursor_pointer()
                    .child(text)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| act(this, cx))),
                on,
                theme::text_muted(),
            )
        };
        let folder_on = self.view == View::Folder;
        div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(
                Segmented::new()
                    .into_div()
                    .child(seg(
                        "usage-view-folder",
                        t!("usage.view_folder").into_owned(),
                        folder_on,
                        cx,
                        |this, cx| {
                            if this.view != View::Folder {
                                let dir = this.dir.clone();
                                this.load(dir, cx);
                            }
                        },
                    ))
                    .child(seg(
                        "usage-view-files",
                        t!("usage.view_files").into_owned(),
                        !folder_on,
                        cx,
                        Self::show_files,
                    )),
            )
            .child(
                Segmented::new()
                    .into_div()
                    .child(seg(
                        "usage-order-big",
                        t!("usage.order_big").into_owned(),
                        !self.smallest,
                        cx,
                        |this, cx| this.set_smallest(false, cx),
                    ))
                    .child(seg(
                        "usage-order-small",
                        t!("usage.order_small").into_owned(),
                        self.smallest,
                        cx,
                        |this, cx| this.set_smallest(true, cx),
                    )),
            )
            .into_any_element()
    }
}

impl Drop for UsageDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.scan_cancel.store(true, Ordering::Relaxed);
    }
}

impl UsageDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "One row: tick, name and place, bar, share and size"
    )]
    fn render_row(
        &self,
        ix: usize,
        row: &UsageRow,
        total: u64,
        biggest: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
        let is_dir = row.is_dir;
        let files_view = self.view == View::Files;
        // In the files view, where the file is, under the starting folder.
        let place = if files_view {
            row.path
                .parent()
                .and_then(|p| p.strip_prefix(&self.root).ok())
                .map(|p| p.display().to_string())
                .filter(|p| !p.is_empty())
        } else {
            row.files
                .filter(|_| is_dir)
                .map(|n| t!("usage.files", count = n).into_owned())
        };
        let this = cx.entity().downgrade();
        let tick_path = row.path.clone();
        let tick = crate::components::Checkbox::new(
            ("usage-tick", ix),
            String::new(),
            self.selected.contains(&row.path),
        )
        .key_stop()
        .on_toggle(move |on, _, cx| {
            let path = tick_path.clone();
            let _ = this.update(cx, |this, cx| this.toggle(path, on, cx));
        });
        let path = row.path.clone();
        let opens = is_dir && !files_view;
        div()
            .id(("usage-row", ix))
            .px(theme::s_8())
            .py(theme::s_2())
            .flex()
            .items_center()
            .gap(theme::s_8())
            .rounded(theme::r_4())
            .text_size(theme::fs_12())
            .hover(|s| s.bg(theme::wash()))
            .child(div().flex_none().child(tick))
            .child(
                div()
                    .id(("usage-name", ix))
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .w(px(260.))
                    .flex_none()
                    .min_w_0()
                    .when(opens, |d| {
                        d.cursor_pointer().on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.load(path.clone(), cx);
                            },
                        ))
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
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(row.name.clone()),
                            )
                            .children(place.map(|p| {
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_color(theme::text_subtle())
                                    .child(p)
                            })),
                    ),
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
            .into_any_element()
    }
}

impl Render for UsageDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "The folder's line, its list of bars and the total, top to bottom"
    )]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth};
        let files_view = self.view == View::Files;
        let (total, pending) = if files_view {
            (self.scanned.as_ref().map_or(0, |s| s.bytes), 0)
        } else {
            (
                self.rows.iter().filter_map(|r| r.bytes).sum(),
                self.rows.iter().filter(|r| r.bytes.is_none()).count(),
            )
        };
        let biggest = self
            .rows
            .iter()
            .filter_map(|r| r.bytes)
            .max()
            .unwrap_or(0)
            .max(1);
        let at_root = self.dir == self.root && !files_view;
        let shown_dir = if files_view { &self.root } else { &self.dir };

        let header = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                Button::new("usage-up", t!("usage.up").into_owned())
                    .disabled(at_root || files_view)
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
                    .child(shown_dir.display().to_string()),
            );

        let rows: Vec<AnyElement> = self
            .rows
            .iter()
            .take(SHOWN)
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, total, biggest, cx))
            .collect();
        let note = |text: String| {
            div()
                .p(theme::s_16())
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(text)
        };
        let list = div()
            .id("usage-list")
            .h(px(340.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .py(theme::s_4())
            .children(rows)
            .when(!files_view && self.rows.len() > SHOWN, |d| {
                d.child(note(
                    t!("usage.more", count = self.rows.len() - SHOWN).into_owned(),
                ))
            })
            .when_some(self.scanning.filter(|_| files_view), |d, n| {
                d.child(note(t!("usage.scanning", count = n).into_owned()))
            })
            .when(
                self.rows.is_empty() && !(files_view && self.scanning.is_some()),
                |d| d.child(note(t!("usage.empty").into_owned())),
            );

        let summary = if files_view {
            self.scanned.as_ref().map_or_default(|s| {
                t!(
                    "usage.files_total",
                    size = arke_core::format::format_size(s.bytes),
                    count = s.files
                )
                .into_owned()
            })
        } else if pending > 0 {
            t!(
                "usage.total_counting",
                size = arke_core::format::format_size(total),
                count = pending
            )
            .into_owned()
        } else {
            t!("usage.total", size = arke_core::format::format_size(total)).into_owned()
        };
        let picked: u64 = self
            .rows
            .iter()
            .filter(|r| self.selected.contains(&r.path))
            .filter_map(|r| r.bytes)
            .sum();
        let count = self.selected.len();
        let footer = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(if count > 0 {
                        t!(
                            "usage.picked",
                            count = count,
                            size = arke_core::format::format_size(picked)
                        )
                        .into_owned()
                    } else {
                        summary
                    }),
            )
            .child(
                Button::new(
                    "usage-delete",
                    t!("usage.delete", count = count).into_owned(),
                )
                .disabled(count == 0)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delete(cx))),
            );

        Dialog::new("usage", t!("usage.title").into_owned())
            .width(DialogWidth::Form)
            .w(px(720.))
            .leaving(self.leaving.then(|| "usage-leave".into()))
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|this, _: &UsageCancel, _, cx| this.close(false, cx)))
            .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.close(false, cx)))
            .child(self.switches(cx))
            .child(header)
            .child(list)
            .child(footer)
            .buttons(DialogButtons::new(
                Button::new("usage-close", t!("usage.close").into_owned())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(false, cx))),
                Button::new(
                    "usage-open",
                    if count > 0 {
                        t!("usage.open_location").into_owned()
                    } else {
                        t!("usage.open").into_owned()
                    },
                )
                .variant(ButtonVariant::Primary)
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
            files: None,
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
        sort_rows(&mut rows, false);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["big", "small", "a", "b"]);
    }

    #[test]
    fn a_folder_lists_its_files_with_their_sizes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.bin"), vec![0u8; 1234]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let mut rows = list(dir.path());
        sort_rows(&mut rows, false);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "x.bin");
        assert_eq!(rows[0].bytes, Some(1234));
        assert!(rows[1].is_dir && rows[1].bytes.is_none());
    }

    #[test]
    fn the_files_scan_keeps_the_heaviest_and_the_lightest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("deep")).unwrap();
        std::fs::write(dir.path().join("deep").join("big.bin"), vec![0u8; 5000]).unwrap();
        std::fs::write(dir.path().join("tiny.txt"), b"x").unwrap();
        std::fs::write(dir.path().join("mid.txt"), vec![0u8; 50]).unwrap();
        let done = scan(dir.path(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(done.files, 3);
        assert_eq!(done.bytes, 5051);
        assert!(done.biggest[0].1.ends_with("big.bin"));
        assert!(done.smallest[0].1.ends_with("tiny.txt"));
        let mut rows = vec![row("a", Some(5)), row("b", Some(1))];
        sort_rows(&mut rows, true);
        assert_eq!(rows[0].name, "b");
    }
}
