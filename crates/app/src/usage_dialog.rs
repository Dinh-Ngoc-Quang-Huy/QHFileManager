//! QHFileManager: disk usage, like WizTree. Scan a drive or a folder (on several threads, see
//! `usage_scan.rs`), then: the folder tree with each folder's share of its parent, size, files,
//! subfolders and when it changed; the extensions that take the room (.dll, .exe, .jpg…), a click
//! on one listing the biggest files of that kind anywhere under the scan; the biggest files
//! overall; and a map of the folder picked, a tile per folder as big as its share. A double click
//! goes to the item in the pane; items can be sent to the Recycle Bin from here. The last scan is
//! kept, so the dialog opens again at once.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use std::time::{Instant, SystemTime};

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, Hsla, KeyBinding,
    UniformListScrollHandle, Window, actions, div, prelude::*, px, uniform_list,
};
use rust_i18n::t;

use crate::shell::Shell;
use crate::theme;
use crate::usage_scan::{FileHit, Tree, ext_of, own_files, scan};

actions!(usage_dialog, [UsageCancel, UsageDelete]);

const CONTEXT: &str = "UsageDialog";

const ROW_H: f32 = 22.;
const LIST_H: f32 = 270.;
const MAP_W: f32 = 1110.;
const MAP_H: f32 = 210.;
/// Maximum leaf tiles drawn on the treemap so hover and repaint stay instant.
const MAP_MAX_TILES: usize = 1200;
/// Maximum folder nesting depth drawn on the treemap.
const MAP_MAX_DEPTH: usize = 5;

/// The last scan, for the dialog to open again without scanning.
static LAST: Mutex<Option<Tree>> = Mutex::new(None);

type OwnFiles = HashMap<u32, Vec<(String, u64, Option<SystemTime>)>>;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", UsageCancel, Some(CONTEXT)),
        KeyBinding::new("delete", UsageDelete, Some(CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UsageEvent {
    /// Show this folder in the pane.
    Open(PathBuf),
    /// Show this file's folder in the pane with the file selected.
    Reveal(PathBuf),
    /// Send these to the Recycle Bin; the dialog stays.
    Delete(Vec<PathBuf>),
    Closed,
}

/// A line of the folder tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Dir {
        id: u32,
        depth: usize,
    },
    /// "[N files]" of a folder: opens to list them.
    Files {
        dir: u32,
        depth: usize,
    },
    File {
        dir: u32,
        ix: usize,
        depth: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Tree,
    Files,
}

enum Status {
    Idle,
    Scanning {
        files: u64,
        bytes: u64,
        started: Instant,
    },
    Done,
}

/// A picked item: where, how big, a folder or not.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pick {
    path: PathBuf,
    bytes: u64,
    is_dir: bool,
}

/// A folder frame on the treemap (dark border + header label, like WizTree).
#[derive(Clone, Debug)]
struct MapFrame {
    rect: Rect,
    dir: u32,
    label: String,
    show_label: bool,
}

/// A leaf tile on the treemap (a file colored by its extension, or a compact folder).
#[derive(Clone, Debug)]
struct MapTile {
    rect: Rect,
    path: PathBuf,
    dir: u32,
    bytes: u64,
    is_dir: bool,
    color: Hsla,
}

pub(crate) struct UsageDialog {
    shell: Arc<dyn Shell>,
    /// What to scan.
    target: PathBuf,
    /// Drives with (free, total).
    drives: Vec<(PathBuf, (u64, u64))>,
    status: Status,
    tree: Option<Tree>,
    lines: Vec<Line>,
    open: HashSet<u32>,
    files_open: HashSet<u32>,
    /// A folder's own files, read when opened.
    own: OwnFiles,
    /// The folder the map shows.
    shown: u32,
    /// Cached treemap layout for `shown` (rebuilt when scan, `shown`, or deletions change).
    map_frames: Vec<MapFrame>,
    map_tiles: Vec<MapTile>,
    /// Tile currently under the pointer on the treemap (for white highlight + preview tooltip).
    hovered: Option<usize>,
    tab: Tab,
    ext: Option<String>,
    picks: Vec<Pick>,
    cancel: Arc<AtomicBool>,
    tree_scroll: UniformListScrollHandle,
    files_scroll: UniformListScrollHandle,
    leaving: bool,
    focus: FocusHandle,
}

impl EventEmitter<UsageEvent> for UsageDialog {}

impl Focusable for UsageDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn size(bytes: u64) -> String {
    arke_core::format::format_size(bytes)
}

#[expect(clippy::cast_precision_loss, reason = "A share shown, not an amount")]
fn share(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        0.
    } else {
        (part as f64 / whole as f64) as f32
    }
}

/// The color of an extension (used identically in the Extension table and the Treemap).
#[expect(clippy::cast_precision_loss, reason = "A hue from a small index")]
fn tint(ix: usize) -> Hsla {
    // Distinct, WizTree-like hues for the top extensions before cycling by golden angle.
    const HUES: [f32; 12] = [
        0.075, // warm orange (.mp4 / #1)
        0.74,  // violet (#2)
        0.33,  // green (#3)
        0.92,  // magenta (#4)
        0.56,  // blue (#5)
        0.14,  // amber/gold (#6)
        0.48,  // teal/cyan (#7)
        0.01,  // red (#8)
        0.22,  // lime (#9)
        0.64,  // indigo (#10)
        0.83,  // pink (#11)
        0.42,  // emerald (#12)
    ];
    let hue = if ix < HUES.len() {
        HUES[ix]
    } else {
        ((ix as f32) * 0.618_034 + 0.075) % 1.
    };
    gpui::hsla(hue, 0.68, 0.48, 1.)
}

/// A rectangle: x, y, width, height.
type Rect = (f32, f32, f32, f32);

/// Squarified treemap: `values` (biggest first) laid out in `rect`.
pub(crate) fn squarify(values: &[f64], rect: Rect) -> Vec<Rect> {
    let (mut x, mut y, mut w, mut h) = rect;
    let total: f64 = values.iter().sum();
    let mut out = Vec::with_capacity(values.len());
    if total <= 0. || w <= 0. || h <= 0. {
        return out;
    }
    let scale = f64::from(w) * f64::from(h) / total;
    let areas: Vec<f64> = values.iter().map(|v| v * scale).collect();
    let worst = |row: &[f64], side: f64| {
        let sum: f64 = row.iter().sum();
        let (max, min) = row
            .iter()
            .fold((0f64, f64::MAX), |(a, b), &v| (a.max(v), b.min(v)));
        if sum <= 0. || min <= 0. {
            return f64::MAX;
        }
        (side * side * max / (sum * sum)).max(sum * sum / (side * side * min))
    };
    let mut i = 0;
    while i < areas.len() {
        let side = f64::from(w.min(h));
        let mut end = i + 1;
        while end < areas.len() && worst(&areas[i..=end], side) <= worst(&areas[i..end], side) {
            end += 1;
        }
        let row = &areas[i..end];
        let sum: f64 = row.iter().sum();
        if w >= h {
            #[expect(clippy::cast_possible_truncation, reason = "Pixels")]
            let col_w = (sum / f64::from(h)) as f32;
            let mut at = y;
            for &a in row {
                #[expect(clippy::cast_possible_truncation, reason = "Pixels")]
                let tile_h = (a / f64::from(col_w.max(0.001))) as f32;
                out.push((x, at, col_w, tile_h));
                at += tile_h;
            }
            x += col_w;
            w -= col_w;
        } else {
            #[expect(clippy::cast_possible_truncation, reason = "Pixels")]
            let row_h = (sum / f64::from(w)) as f32;
            let mut at = x;
            for &a in row {
                #[expect(clippy::cast_possible_truncation, reason = "Pixels")]
                let tile_w = (a / f64::from(row_h.max(0.001))) as f32;
                out.push((at, y, tile_w, row_h));
                at += tile_w;
            }
            y += row_h;
            h -= row_h;
        }
        i = end;
    }
    out
}

/// The tree's lines: each folder, then (when open) its subfolders, then its files line and,
/// when that is open, its files.
fn flatten(
    tree: &Tree,
    open: &HashSet<u32>,
    files_open: &HashSet<u32>,
    own: &OwnFiles,
) -> Vec<Line> {
    fn walk(
        tree: &Tree,
        id: u32,
        depth: usize,
        sets: (&HashSet<u32>, &HashSet<u32>, &OwnFiles),
        out: &mut Vec<Line>,
    ) {
        let (open, files_open, own) = sets;
        out.push(Line::Dir { id, depth });
        if !open.contains(&id) || out.len() > 200_000 {
            return;
        }
        let node = &tree.nodes[id as usize];
        for &child in &node.children {
            walk(tree, child, depth + 1, sets, out);
        }
        if node.own_files > 0 {
            out.push(Line::Files {
                dir: id,
                depth: depth + 1,
            });
            if files_open.contains(&id) {
                let count = own.get(&id).map_or(0, Vec::len);
                out.extend((0..count).map(|ix| Line::File {
                    dir: id,
                    ix,
                    depth: depth + 2,
                }));
            }
        }
    }
    let mut out = Vec::new();
    if !tree.nodes.is_empty() {
        walk(tree, 0, 0, (open, files_open, own), &mut out);
    }
    out
}

impl UsageDialog {
    pub(crate) fn new(
        dir: PathBuf,
        shell: Arc<dyn Shell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let last = LAST
            .lock()
            .take()
            .filter(|t| arke_core::path::same(&t.root, &dir));
        let mut this = Self {
            shell,
            target: dir,
            drives: Vec::new(),
            status: Status::Idle,
            tree: None,
            lines: Vec::new(),
            open: HashSet::from([0]),
            files_open: HashSet::new(),
            own: HashMap::new(),
            shown: 0,
            map_frames: Vec::new(),
            map_tiles: Vec::new(),
            hovered: None,
            tab: Tab::Tree,
            ext: None,
            picks: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            tree_scroll: UniformListScrollHandle::new(),
            files_scroll: UniformListScrollHandle::new(),
            leaving: false,
            focus,
        };
        this.load_drives(cx);
        if let Some(tree) = last {
            this.tree = Some(tree);
            this.status = Status::Done;
            this.relist();
            this.rebuild_map();
        } else {
            this.start(cx);
        }
        this
    }

    fn load_drives(&self, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.shell);
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("usage-drives", move || {
            let roots: Vec<PathBuf> = (b'A'..=b'Z')
                .map(|l| PathBuf::from(format!("{}:\\", char::from(l))))
                .collect();
            let _ = tx.send(shell.disk_spaces(&roots));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(drives) = rx.recv_async().await {
                let _ = this.update(cx, |this, cx| {
                    this.drives = drives;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Scans `target`, dropping the scan shown.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);
        self.tree = None;
        self.lines.clear();
        self.open = HashSet::from([0]);
        self.files_open.clear();
        self.own.clear();
        self.shown = 0;
        self.map_frames.clear();
        self.map_tiles.clear();
        self.hovered = None;
        self.ext = None;
        self.picks.clear();
        self.status = Status::Scanning {
            files: 0,
            bytes: 0,
            started: Instant::now(),
        };
        let root = self.target.clone();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
        let (tx, rx) = flume::unbounded();
        crate::explorer::spawn_thread("usage-scan", move || {
            let progress_tx = tx.clone();
            let tree = scan(&root, threads, &cancel, &|files, bytes| {
                let _ = progress_tx.send(Err((files, bytes)));
            });
            if let Some(tree) = tree {
                let _ = tx.send(Ok(tree));
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(message) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    match message {
                        Err((files, bytes)) => {
                            if let Status::Scanning {
                                files: f, bytes: b, ..
                            } = &mut this.status
                            {
                                *f = files;
                                *b = bytes;
                            }
                        }
                        Ok(tree) => {
                            this.tree = Some(tree);
                            this.status = Status::Done;
                            this.relist();
                            this.rebuild_map();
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

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.status = Status::Idle;
        cx.notify();
    }

    fn relist(&mut self) {
        self.lines = self.tree.as_ref().map_or_else(Vec::new, |tree| {
            flatten(tree, &self.open, &self.files_open, &self.own)
        });
    }

    /// Recomputes the WizTree-style treemap (nested folder frames + file tiles colored by
    /// extension) for `self.shown`.
    fn rebuild_map(&mut self) {
        self.map_frames.clear();
        self.map_tiles.clear();
        self.hovered = None;
        let Some(tree) = &self.tree else {
            return;
        };
        if tree.nodes.get(self.shown as usize).is_none() {
            return;
        }
        let ext_ix: HashMap<&str, usize> = tree
            .exts
            .iter()
            .enumerate()
            .map(|(i, e)| (e.ext.as_str(), i))
            .collect();
        let color_of = |name: &str| {
            let ext = ext_of(name);
            ext_ix
                .get(ext.as_str())
                .map_or_else(|| gpui::hsla(0., 0., 0.45, 1.), |&ix| tint(ix))
        };
        enum Entry<'a> {
            Dir(u32, u64),
            File(&'a str, u64),
            Rest(u64),
        }
        impl Entry<'_> {
            const fn bytes(&self) -> u64 {
                match *self {
                    Self::Dir(_, b) | Self::File(_, b) | Self::Rest(b) => b,
                }
            }
        }
        #[expect(clippy::too_many_arguments, reason = "Recursive treemap layout")]
        fn layout_dir(
            tree: &Tree,
            id: u32,
            rect: Rect,
            depth: usize,
            color_of: &dyn Fn(&str) -> Hsla,
            frames: &mut Vec<MapFrame>,
            tiles: &mut Vec<MapTile>,
        ) {
            if tiles.len() >= MAP_MAX_TILES {
                return;
            }
            let node = &tree.nodes[id as usize];
            let (x, y, w, h) = rect;
            let mut inner = (x + 1., y + 1., w - 2., h - 2.);
            if depth > 0 {
                let show_label = w >= 48. && h >= 26.;
                let name = if id == 0 {
                    tree.root.display().to_string()
                } else {
                    node.name.to_string()
                };
                frames.push(MapFrame {
                    rect,
                    dir: id,
                    label: format!("{name} ({})", size(node.bytes)),
                    show_label,
                });
                if show_label {
                    inner = (x + 1., y + 13., w - 2., h - 14.);
                }
            }
            if inner.2 < 2. || inner.3 < 2. {
                return;
            }
            let mut entries: Vec<Entry<'_>> =
                Vec::with_capacity(node.children.len().min(60) + node.top_files.len() + 1);
            for &c in node.children.iter().take(60) {
                let b = tree.nodes[c as usize].bytes;
                if b > 0 {
                    entries.push(Entry::Dir(c, b));
                }
            }
            let mut listed_own = 0u64;
            for (name, bytes) in &node.top_files {
                if *bytes > 0 {
                    listed_own += *bytes;
                    entries.push(Entry::File(name, *bytes));
                }
            }
            let rest = node.own_bytes.saturating_sub(listed_own);
            if rest > 0 {
                entries.push(Entry::Rest(rest));
            }
            if entries.is_empty() {
                return;
            }
            entries.sort_by_key(|e| std::cmp::Reverse(e.bytes()));
            #[expect(clippy::cast_precision_loss, reason = "Treemap areas")]
            let values: Vec<f64> = entries.iter().map(|e| e.bytes() as f64).collect();
            let rects = squarify(&values, inner);
            let dir_path = tree.path(id);
            for (entry, r) in entries.into_iter().zip(rects) {
                if tiles.len() >= MAP_MAX_TILES {
                    break;
                }
                if r.2 < 2.5 || r.3 < 2.5 {
                    continue;
                }
                match entry {
                    Entry::Dir(cid, bytes) => {
                        let cnode = &tree.nodes[cid as usize];
                        let has_inside = !cnode.children.is_empty() || !cnode.top_files.is_empty();
                        if depth + 1 < MAP_MAX_DEPTH && r.2 >= 16. && r.3 >= 16. && has_inside {
                            layout_dir(tree, cid, r, depth + 1, color_of, frames, tiles);
                        } else {
                            let color = cnode
                                .top_files
                                .first()
                                .map_or_else(|| gpui::hsla(0., 0., 0.42, 1.), |(n, _)| color_of(n));
                            tiles.push(MapTile {
                                rect: r,
                                path: tree.path(cid),
                                dir: cid,
                                bytes,
                                is_dir: true,
                                color,
                            });
                        }
                    }
                    Entry::File(name, bytes) => {
                        tiles.push(MapTile {
                            rect: r,
                            path: dir_path.join(name),
                            dir: id,
                            bytes,
                            is_dir: false,
                            color: color_of(name),
                        });
                    }
                    Entry::Rest(bytes) => {
                        tiles.push(MapTile {
                            rect: r,
                            path: dir_path.clone(),
                            dir: id,
                            bytes,
                            is_dir: true,
                            color: gpui::hsla(0., 0., 0.42, 1.),
                        });
                    }
                }
            }
        }
        layout_dir(
            tree,
            self.shown,
            (0., 0., MAP_W - 2., MAP_H - 2.),
            0,
            &color_of,
            &mut self.map_frames,
            &mut self.map_tiles,
        );
    }

    fn toggle_open(&mut self, id: u32, cx: &mut Context<Self>) {
        if !self.open.remove(&id) {
            self.open.insert(id);
        }
        self.relist();
        cx.notify();
    }

    fn toggle_files(&mut self, dir: u32, cx: &mut Context<Self>) {
        if !self.files_open.remove(&dir) {
            if let Some(tree) = &self.tree {
                let path = tree.path(dir);
                self.own.entry(dir).or_insert_with(|| own_files(&path));
            }
            self.files_open.insert(dir);
        }
        self.relist();
        cx.notify();
    }

    /// Shows folder `id` on the map and opens the tree down to it.
    fn show(&mut self, id: u32, cx: &mut Context<Self>) {
        let changed = self.shown != id;
        self.shown = id;
        if let Some(tree) = &self.tree {
            let mut at = tree.nodes[id as usize].parent;
            while at != crate::usage_scan::NO_PARENT {
                self.open.insert(at);
                at = tree.nodes[at as usize].parent;
            }
            self.picks = vec![Pick {
                path: tree.path(id),
                bytes: tree.nodes[id as usize].bytes,
                is_dir: true,
            }];
        }
        self.relist();
        if changed {
            self.rebuild_map();
        }
        if let Some(ix) = self.lines.iter().position(|l| {
            *l == Line::Dir {
                id,
                depth: l.depth(),
            }
        }) {
            self.tree_scroll
                .scroll_to_item(ix, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Expands the tree down to `dir`, opens its `[N files]` list, and scrolls straight to the
    /// clicked file (just like WizTree).
    fn reveal_file_in_tree(&mut self, dir: u32, file_name: &str) {
        self.tab = Tab::Tree;
        if let Some(tree) = &self.tree {
            let mut at = dir;
            while at != crate::usage_scan::NO_PARENT {
                self.open.insert(at);
                at = tree.nodes[at as usize].parent;
            }
            let path = tree.path(dir);
            self.own.entry(dir).or_insert_with(|| own_files(&path));
            self.files_open.insert(dir);
        }
        self.relist();
        let file_ix = self.own.get(&dir).and_then(|files| {
            files
                .iter()
                .position(|(name, _, _)| name.eq_ignore_ascii_case(file_name))
        });
        let target_line = file_ix
            .and_then(|fi| {
                self.lines.iter().position(|l| {
                    matches!(*l, Line::File { dir: d, ix, .. } if d == dir && ix == fi)
                })
            })
            .or_else(|| {
                self.lines
                    .iter()
                    .position(|l| matches!(*l, Line::Dir { id, .. } if id == dir))
            });
        if let Some(ix) = target_line {
            self.tree_scroll
                .scroll_to_item(ix, gpui::ScrollStrategy::Center);
        }
    }

    /// A click on an item: picks it (Ctrl adds to the picks); a double click goes to it.
    fn click(&mut self, pick: Pick, event: &ClickEvent, cx: &mut Context<Self>) {
        if event.click_count() >= 2 {
            self.go(&pick, cx);
            return;
        }
        if event.modifiers().control {
            if let Some(at) = self.picks.iter().position(|p| p.path == pick.path) {
                self.picks.remove(at);
            } else {
                self.picks.push(pick);
            }
        } else {
            self.picks = vec![pick];
        }
        cx.notify();
    }

    fn go(&mut self, pick: &Pick, cx: &mut Context<Self>) {
        let event = if pick.is_dir {
            UsageEvent::Open(pick.path.clone())
        } else {
            UsageEvent::Reveal(pick.path.clone())
        };
        self.leave(event, cx);
    }

    fn leave(&mut self, event: UsageEvent, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(tree) = self.tree.take() {
            *LAST.lock() = Some(tree);
        }
        cx.emit(event);
    }

    /// Sends the picked items to the Recycle Bin and takes them out of the scan.
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.picks.is_empty() || self.leaving {
            return;
        }
        let picks = std::mem::take(&mut self.picks);
        if let Some(tree) = &mut self.tree {
            for pick in &picks {
                if pick.path != tree.root {
                    tree.remove(&pick.path, pick.bytes);
                }
            }
            if tree.nodes.len() <= self.shown as usize {
                self.shown = 0;
            }
            // Folders whose own files are listed: read again.
            let dirs: Vec<u32> = self.own.keys().copied().collect();
            for dir in dirs {
                self.own.insert(dir, own_files(&tree.path(dir)));
            }
        }
        self.relist();
        self.rebuild_map();
        let paths = picks.into_iter().map(|p| p.path).collect();
        cx.emit(UsageEvent::Delete(paths));
        cx.notify();
    }

    /// The files listed in the Files tab: the biggest of the extension picked, or overall.
    fn hits(&self) -> &[FileHit] {
        let Some(tree) = &self.tree else {
            return &[];
        };
        match &self.ext {
            Some(ext) => tree.by_ext.get(ext).map_or(&[], Vec::as_slice),
            None => &tree.top,
        }
    }

    fn when(&self, time: Option<SystemTime>) -> String {
        time.and_then(|t| self.shell.local_parts(t))
            .map_or_default(|[y, mo, d, h, mi, _]| format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}"))
    }

    fn picked(&self, path: &std::path::Path) -> bool {
        self.picks.iter().any(|p| p.path == path)
    }
}

impl Line {
    const fn depth(&self) -> usize {
        match *self {
            Self::Dir { depth, .. } | Self::Files { depth, .. } | Self::File { depth, .. } => depth,
        }
    }
}

/// A cell of fixed width, right aligned, muted.
fn cell(width: f32, text: String) -> gpui::Div {
    div()
        .w(px(width))
        .flex_none()
        .text_right()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(theme::text_muted())
        .child(text)
}

/// A share as a bar with its percentage.
fn share_cell(part: f32) -> gpui::Div {
    div()
        .w(px(96.))
        .flex_none()
        .h(px(16.))
        .relative()
        .rounded(theme::r_4())
        .bg(theme::wash())
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(gpui::relative(part.clamp(0., 1.)))
                .rounded(theme::r_4())
                .bg(theme::signal().opacity(0.35)),
        )
        .child(
            div()
                .absolute()
                .right(theme::s_4())
                .top_0()
                .h_full()
                .flex()
                .items_center()
                .text_color(theme::text())
                .child(format!("{:.1} %", part * 100.)),
        )
}

fn header(cols: Vec<(f32, String)>, first: String) -> gpui::Div {
    cols.into_iter().fold(
        div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .h(px(ROW_H))
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .border_b_1()
            .border_color(theme::line())
            .child(div().flex_1().min_w_0().child(first)),
        |row, (w, text)| row.child(cell(w, text).text_color(theme::text_subtle())),
    )
}

impl UsageDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "A folder, its files line or a file: what each shows, then the row"
    )]
    fn tree_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(range.len());
        for ix in range {
            let Some(&line) = self.lines.get(ix) else {
                break;
            };
            let depth = line.depth();
            #[expect(clippy::cast_precision_loss, reason = "An indent")]
            let indent = px(16. * depth.min(40) as f32);
            let (toggle, icon, name, part, bytes, files, folders, modified, pick, denied) =
                match line {
                    Line::Dir { id, .. } => {
                        let node = &tree.nodes[id as usize];
                        let parent_bytes = if node.parent == crate::usage_scan::NO_PARENT {
                            node.bytes
                        } else {
                            tree.nodes[node.parent as usize].bytes
                        };
                        let opens = !node.children.is_empty() || node.own_files > 0;
                        let toggle = opens.then_some((self.open.contains(&id), id, false));
                        let name = if id == 0 {
                            tree.root.display().to_string()
                        } else {
                            node.name.to_string()
                        };
                        (
                            toggle,
                            crate::assets::Icon::Folder,
                            name,
                            share(node.bytes, parent_bytes),
                            node.bytes,
                            node.files.to_string(),
                            node.folders.to_string(),
                            self.when(node.modified),
                            Pick {
                                path: tree.path(id),
                                bytes: node.bytes,
                                is_dir: true,
                            },
                            node.denied,
                        )
                    }
                    Line::Files { dir, .. } => {
                        let node = &tree.nodes[dir as usize];
                        (
                            Some((self.files_open.contains(&dir), dir, true)),
                            crate::assets::Icon::PageLine,
                            t!("usage.own_files", count = node.own_files).into_owned(),
                            share(node.own_bytes, node.bytes),
                            node.own_bytes,
                            node.own_files.to_string(),
                            String::new(),
                            String::new(),
                            Pick {
                                path: tree.path(dir),
                                bytes: node.bytes,
                                is_dir: true,
                            },
                            false,
                        )
                    }
                    Line::File { dir, ix: at, .. } => {
                        let node = &tree.nodes[dir as usize];
                        let Some((name, len, modified)) =
                            self.own.get(&dir).and_then(|f| f.get(at))
                        else {
                            continue;
                        };
                        (
                            None,
                            crate::assets::Icon::PageLine,
                            name.clone(),
                            share(*len, node.bytes),
                            *len,
                            String::new(),
                            String::new(),
                            self.when(*modified),
                            Pick {
                                path: tree.path(dir).join(name),
                                bytes: *len,
                                is_dir: false,
                            },
                            false,
                        )
                    }
                };
            let picked = self.picked(&pick.path) && !matches!(line, Line::Files { .. });
            let toggle_el = div()
                .id(("usage-toggle", ix))
                .w(px(14.))
                .flex_none()
                .text_color(theme::text_subtle())
                .when_some(toggle, |d, (is_open, id, of_files)| {
                    d.cursor_pointer()
                        .child(if is_open { "▾" } else { "▸" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            if of_files {
                                this.toggle_files(id, cx);
                            } else {
                                this.toggle_open(id, cx);
                            }
                        }))
                });
            let shows = match line {
                Line::Dir { id, .. } => Some(id),
                _ => None,
            };
            let files_of = match line {
                Line::Files { dir, .. } => Some(dir),
                _ => None,
            };
            let row = div()
                .id(("usage-line", ix))
                .w_full()
                .h(px(ROW_H))
                .px(theme::s_8())
                .flex()
                .items_center()
                .gap(theme::s_8())
                .text_size(theme::fs_12())
                .cursor_pointer()
                .when(picked, |d| d.bg(theme::signal().opacity(0.18)))
                .when(!picked, |d| d.hover(|s| s.bg(theme::wash())))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if let Some(dir) = files_of {
                        this.toggle_files(dir, cx);
                        return;
                    }
                    if let Some(id) = shows
                        && this.shown != id
                    {
                        this.shown = id;
                        this.rebuild_map();
                    }
                    this.click(pick.clone(), event, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(theme::s_4())
                        .pl(indent)
                        .child(toggle_el)
                        .child(
                            gpui::svg()
                                .path(icon.path())
                                .size(theme::s_16())
                                .flex_none()
                                .text_color(if shows.is_some() {
                                    theme::signal()
                                } else {
                                    theme::text_subtle()
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .when(denied, |d| d.text_color(theme::text_subtle()))
                                .child(if denied {
                                    format!("{name} ({})", t!("usage.denied"))
                                } else {
                                    name
                                }),
                        ),
                )
                .child(share_cell(part))
                .child(cell(76., size(bytes)))
                .child(cell(70., files))
                .child(cell(60., folders))
                .child(cell(112., modified));
            rows.push(row.into_any_element());
        }
        rows
    }

    fn file_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let total = tree.nodes.first().map_or(0, |n| n.bytes);
        let hits = self.hits();
        let mut rows = Vec::with_capacity(range.len());
        for ix in range {
            let Some(hit) = hits.get(ix) else {
                break;
            };
            let folder = tree.path(hit.dir);
            let path = folder.join(&*hit.name);
            let pick = Pick {
                path: path.clone(),
                bytes: hit.bytes,
                is_dir: false,
            };
            let picked = self.picked(&path);
            let place = folder.strip_prefix(&tree.root).map_or_else(
                |_| folder.display().to_string(),
                |p| p.display().to_string(),
            );
            rows.push(
                div()
                    .id(("usage-file", ix))
                    .w_full()
                    .h(px(ROW_H))
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .text_size(theme::fs_12())
                    .cursor_pointer()
                    .when(picked, |d| d.bg(theme::signal().opacity(0.18)))
                    .when(!picked, |d| d.hover(|s| s.bg(theme::wash())))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.click(pick.clone(), event, cx);
                    }))
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(hit.name.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(theme::text_subtle())
                            .child(place),
                    )
                    .child(share_cell(share(hit.bytes, total)))
                    .child(cell(76., size(hit.bytes)))
                    .into_any_element(),
            );
        }
        rows
    }

    /// The extensions, biggest first; a click lists that kind's biggest files.
    fn render_exts(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(tree) = &self.tree else {
            return div().into_any_element();
        };
        let total = tree.nodes.first().map_or(0, |n| n.bytes);
        let rows: Vec<AnyElement> = tree
            .exts
            .iter()
            .take(300)
            .enumerate()
            .map(|(ix, stat)| {
                let on = self.ext.as_deref() == Some(stat.ext.as_str());
                let ext = stat.ext.clone();
                let label = if stat.ext.is_empty() {
                    t!("usage.no_ext").into_owned()
                } else {
                    format!(".{}", stat.ext)
                };
                div()
                    .id(("usage-ext", ix))
                    .w_full()
                    .h(px(ROW_H))
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .text_size(theme::fs_12())
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::signal().opacity(0.18)))
                    .when(!on, |d| d.hover(|s| s.bg(theme::wash())))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.ext.as_deref() == Some(ext.as_str()) {
                            this.ext = None;
                        } else {
                            this.ext = Some(ext.clone());
                            this.tab = Tab::Files;
                        }
                        this.picks.clear();
                        this.files_scroll
                            .scroll_to_item(0, gpui::ScrollStrategy::Top);
                        cx.notify();
                    }))
                    .child(div().size(px(10.)).flex_none().rounded(px(2.)).bg(tint(ix)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label),
                    )
                    .child(share_cell(share(stat.bytes, total)))
                    .child(cell(70., size(stat.bytes)))
                    .child(cell(60., stat.files.to_string()))
                    .into_any_element()
            })
            .collect();
        div()
            .w(px(380.))
            .flex_none()
            .flex()
            .flex_col()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .overflow_hidden()
            .child(header(
                vec![
                    (96., t!("usage.col_percent_all").into_owned()),
                    (70., t!("usage.col_size").into_owned()),
                    (60., t!("usage.col_files").into_owned()),
                ],
                t!("usage.col_ext").into_owned(),
            ))
            .child(
                div()
                    .id("usage-exts")
                    .h(px(LIST_H))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The WizTree-style treemap of the folder shown: nested folder frames and individual file
    /// tiles colored by extension, with hover highlight and a floating preview tooltip.
    #[expect(
        clippy::too_many_lines,
        reason = "Folder frames, file tiles, hover border and preview tooltip"
    )]
    fn render_map(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut map = div()
            .relative()
            .w(px(MAP_W))
            .h(px(MAP_H))
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .overflow_hidden()
            .bg(gpui::hsla(0., 0., 0.14, 1.));
        let Some(tree) = &self.tree else {
            return map.into_any_element();
        };
        let total = tree.nodes.first().map_or(0, |n| n.bytes);
        // Folder frames (background borders + header labels, drawn underneath leaf tiles).
        for (ix, frame) in self.map_frames.iter().enumerate() {
            let (x, y, w, h) = frame.rect;
            let dir = frame.dir;
            let mut box_el = div()
                .id(("usage-frame", ix))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .border_1()
                .border_color(gpui::hsla(0., 0., 0.08, 1.))
                .bg(gpui::hsla(0., 0., 0.18, 1.))
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        if let Some(tree) = &this.tree {
                            let pick = Pick {
                                path: tree.path(dir),
                                bytes: 0,
                                is_dir: true,
                            };
                            this.go(&pick, cx);
                        }
                    } else {
                        this.show(dir, cx);
                    }
                }));
            if frame.show_label {
                box_el = box_el.child(
                    div()
                        .h(px(13.))
                        .px(px(3.))
                        .flex()
                        .items_center()
                        .text_size(px(10.))
                        .text_color(gpui::hsla(0., 0., 0.88, 1.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(frame.label.clone()),
                );
            }
            map = map.child(box_el);
        }
        // Leaf tiles (individual files colored by extension, plus compact folders).
        for (ix, tile) in self.map_tiles.iter().enumerate() {
            let (x, y, w, h) = tile.rect;
            let hovered = self.hovered == Some(ix);
            let picked = self.picked(&tile.path);
            let pick = Pick {
                path: tile.path.clone(),
                bytes: tile.bytes,
                is_dir: tile.is_dir,
            };
            let dir = tile.dir;
            let is_dir = tile.is_dir;
            let el = div()
                .id(("usage-tile", ix))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .bg(tile.color)
                .border_1()
                .border_color(if hovered || picked {
                    gpui::white()
                } else {
                    gpui::hsla(tile.color.h, tile.color.s, (tile.color.l - 0.2).max(0.08), 1.)
                })
                .cursor_pointer()
                .on_hover(cx.listener(move |this, &inside, _, cx| {
                    if inside {
                        if this.hovered != Some(ix) {
                            this.hovered = Some(ix);
                            cx.notify();
                        }
                    } else if this.hovered == Some(ix) {
                        this.hovered = None;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count() >= 2 {
                        this.go(&pick, cx);
                    } else if is_dir {
                        this.show(dir, cx);
                    } else {
                        if let Some(name) = pick.path.file_name().and_then(|n| n.to_str()) {
                            this.reveal_file_in_tree(dir, name);
                        }
                        this.click(pick.clone(), event, cx);
                    }
                }));
            map = map.child(el);
        }
        // Crisp white highlight outline on top of hovered tile + floating WizTree preview tooltip.
        if let Some(tile) = self.hovered.and_then(|ix| self.map_tiles.get(ix)) {
            let (x, y, w, h) = tile.rect;
            map = map.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w.max(0.)))
                    .h(px(h.max(0.)))
                    .border_2()
                    .border_color(gpui::white()),
            );
            let tip_w = 420f32.min(MAP_W - 16.);
            let tip_h = 44f32;
            let tx = if x + w + 8. + tip_w <= MAP_W {
                x + w + 8.
            } else {
                (x - tip_w - 8.).max(6.)
            };
            let ty = if y + tip_h + 6. <= MAP_H {
                y.max(6.)
            } else {
                (MAP_H - tip_h - 6.).max(6.)
            };
            let pct = share(tile.bytes, total) * 100.;
            map = map.child(
                div()
                    .absolute()
                    .left(px(tx))
                    .top(px(ty))
                    .max_w(px(tip_w))
                    .px(theme::s_8())
                    .py(theme::s_4())
                    .rounded(theme::r_4())
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::surface())
                    .text_size(theme::fs_12())
                    .text_color(theme::text())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(tile.path.display().to_string()),
                    )
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{}: {}  ({pct:.1} %)",
                                t!("usage.col_size"),
                                size(tile.bytes)
                            )),
                    ),
            );
        }
        map.into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "The drives, the folder and the scan's status"
    )]
    fn render_top(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::components::{Button, ButtonVariant};
        let scanning = matches!(self.status, Status::Scanning { .. });
        let drives = self
            .drives
            .iter()
            .enumerate()
            .map(|(ix, (root, (free, total)))| {
                let root = root.clone();
                let used = total.saturating_sub(*free);
                let label = format!(
                    "{}  {} / {}",
                    root.display().to_string().trim_end_matches('\\'),
                    size(used),
                    size(*total)
                );
                Button::new(("usage-drive", ix), label)
                    .disabled(scanning)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.target.clone_from(&root);
                        this.start(cx);
                    }))
            });
        let status = match &self.status {
            Status::Idle => t!("usage.idle").into_owned(),
            Status::Scanning {
                files,
                bytes,
                started,
            } => t!(
                "usage.scanning",
                count = files,
                size = size(*bytes),
                secs = started.elapsed().as_secs()
            )
            .into_owned(),
            Status::Done => self.tree.as_ref().map_or_default(|tree| {
                let root = &tree.nodes[0];
                t!(
                    "usage.done",
                    secs = format!("{:.1}", tree.took.as_secs_f32()),
                    count = root.files,
                    folders = root.folders,
                    size = size(root.bytes)
                )
                .into_owned()
            }),
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::s_6())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("usage.drives").into_owned()),
                    )
                    .children(drives),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(theme::fs_12())
                                    .child(self.target.display().to_string()),
                            )
                            .child(
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(status),
                            ),
                    )
                    .child(if scanning {
                        Button::new("usage-stop", t!("usage.stop").into_owned())
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop(cx)))
                    } else {
                        Button::new("usage-scan", t!("usage.rescan").into_owned())
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start(cx)))
                    }),
            )
            .into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::components::{Segmented, segment};
        let tab = |id: &'static str, text: String, which: Tab, cx: &mut Context<Self>| {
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
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tab = which;
                        cx.notify();
                    })),
                self.tab == which,
                theme::text_muted(),
            )
        };
        let files_label = match &self.ext {
            Some(ext) if ext.is_empty() => t!("usage.tab_files_of", ext = t!("usage.no_ext")),
            Some(ext) => t!("usage.tab_files_of", ext = format!(".{ext}")),
            None => t!("usage.tab_files"),
        }
        .into_owned();
        div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(
                Segmented::new()
                    .into_div()
                    .child(tab(
                        "usage-tab-tree",
                        t!("usage.tab_tree").into_owned(),
                        Tab::Tree,
                        cx,
                    ))
                    .child(tab("usage-tab-files", files_label, Tab::Files, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("usage.hint").into_owned()),
            )
            .into_any_element()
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
        reason = "Drives and status, the tree and the extensions, the map, the actions"
    )]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth};
        let main = match self.tab {
            Tab::Tree => {
                let list = uniform_list(
                    "usage-tree",
                    self.lines.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| this.tree_rows(range, cx)),
                )
                .track_scroll(&self.tree_scroll)
                .w_full()
                .h(px(LIST_H));
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(header(
                        vec![
                            (96., t!("usage.col_percent").into_owned()),
                            (76., t!("usage.col_size").into_owned()),
                            (70., t!("usage.col_files").into_owned()),
                            (60., t!("usage.col_folders").into_owned()),
                            (112., t!("usage.col_modified").into_owned()),
                        ],
                        t!("usage.col_folder").into_owned(),
                    ))
                    .child(list)
            }
            Tab::Files => {
                let count = self.hits().len();
                let list = uniform_list(
                    "usage-files",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.file_rows(range, cx)),
                )
                .track_scroll(&self.files_scroll)
                .w_full()
                .h(px(LIST_H));
                let files_header = div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::s_8())
                    .h(px(ROW_H))
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .w(px(260.))
                            .flex_none()
                            .child(t!("usage.col_name").into_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(t!("usage.col_folder").into_owned()),
                    )
                    .child(
                        cell(96., t!("usage.col_percent_all").into_owned())
                            .text_color(theme::text_subtle()),
                    )
                    .child(
                        cell(76., t!("usage.col_size").into_owned())
                            .text_color(theme::text_subtle()),
                    );
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(files_header)
                    .child(list)
            }
        };
        let main = div()
            .flex_1()
            .min_w_0()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .overflow_hidden()
            .child(main);
        let empty = self.tree.is_none();
        let picked: u64 = self.picks.iter().map(|p| p.bytes).sum();
        let count = self.picks.len();
        let hover_line = self
            .hovered
            .and_then(|ix| self.map_tiles.get(ix))
            .map(|t| format!("{}  ({})", t.path.display(), size(t.bytes)))
            .or_else(|| {
                (count > 0).then(|| {
                    t!("usage.picked", count = count, size = size(picked)).into_owned()
                })
            })
            .unwrap_or_default();
        let footer = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(hover_line),
            )
            .child(
                Button::new(
                    "usage-delete",
                    t!("usage.delete", count = count).into_owned(),
                )
                .disabled(count == 0)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.delete(cx))),
            );
        let parent_id = self.tree.as_ref().and_then(|t| {
            let p = t.nodes.get(self.shown as usize)?.parent;
            (p != crate::usage_scan::NO_PARENT).then_some(p)
        });
        let shown = self
            .tree
            .as_ref()
            .map_or_default(|t| t.path(self.shown).display().to_string());
        Dialog::new("usage", t!("usage.title").into_owned())
            .width(DialogWidth::Form)
            .w(px(MAP_W + 50.))
            .leaving(self.leaving.then(|| "usage-leave".into()))
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|this, _: &UsageCancel, _, cx| {
                this.leave(UsageEvent::Closed, cx);
            }))
            .on_action(cx.listener(|this, _: &UsageDelete, _, cx| {
                this.delete(cx);
            }))
            .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                this.leave(UsageEvent::Closed, cx);
            }))
            .child(self.render_top(cx))
            .when(!empty, |d| {
                d.child(self.render_tabs(cx))
                    .child(
                        div()
                            .flex()
                            .gap(theme::s_8())
                            .child(main)
                            .child(self.render_exts(cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .when_some(parent_id, |row, pid| {
                                row.child(
                                    Button::new("usage-map-up", "↑")
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            this.show(pid, cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(t!("usage.map", path = shown).into_owned()),
                            ),
                    )
                    .child(self.render_map(cx))
                    .child(footer)
            })
            .buttons(DialogButtons::new(
                Button::new("usage-close", t!("usage.close").into_owned()).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.leave(UsageEvent::Closed, cx);
                    },
                )),
                Button::new("usage-go", t!("usage.go").into_owned())
                    .variant(ButtonVariant::Primary)
                    .disabled(count != 1)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(pick) = this.picks.first().cloned() {
                            this.go(&pick, cx);
                        }
                    })),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_fills_its_rectangle() {
        let tiles = squarify(&[60., 25., 10., 5.], (0., 0., 200., 100.));
        assert_eq!(tiles.len(), 4);
        let area: f32 = tiles.iter().map(|t| t.2 * t.3).sum();
        assert!((area - 20_000.).abs() < 1.);
        for (x, y, w, h) in &tiles {
            assert!(*x >= -0.01 && *y >= -0.01 && x + w <= 200.01 && y + h <= 100.01);
        }
        // The biggest takes 60 %.
        assert!((tiles[0].2 * tiles[0].3 - 12_000.).abs() < 1.);
    }
}
