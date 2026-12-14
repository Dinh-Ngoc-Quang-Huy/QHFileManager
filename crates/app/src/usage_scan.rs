//! QHFileManager: the disk usage scan, like WizTree. Walks a folder or a whole drive on several
//! threads at once and keeps every folder (its size, files, subfolders and when it changed), the
//! room each file extension takes, and the biggest files, overall and per extension. Single
//! files are not kept (a drive has millions); a folder's own files are listed when it is opened.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Biggest files kept in all.
const TOP_FILES: usize = 1000;
/// Biggest files kept per extension.
const TOP_PER_EXT: usize = 300;
/// Biggest own files kept per folder (for the WizTree-style treemap).
const TOP_OWN_FILES: usize = 64;

/// No parent: the scanned folder itself.
pub(crate) const NO_PARENT: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub(crate) name: Box<str>,
    pub(crate) parent: u32,
    /// Everything under it.
    pub(crate) bytes: u64,
    pub(crate) files: u64,
    pub(crate) folders: u64,
    /// Its own files only.
    pub(crate) own_bytes: u64,
    pub(crate) own_files: u64,
    pub(crate) modified: Option<SystemTime>,
    /// Biggest first, once the scan is done.
    pub(crate) children: Vec<u32>,
    /// This folder's own biggest files (name, bytes), biggest first, for the treemap.
    pub(crate) top_files: Vec<(Box<str>, u64)>,
    /// It couldn't be read (no access).
    pub(crate) denied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtStat {
    /// Lower case, without the dot; empty for files with no extension.
    pub(crate) ext: String,
    pub(crate) bytes: u64,
    pub(crate) files: u64,
}

/// A file among the biggest.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FileHit {
    pub(crate) bytes: u64,
    pub(crate) dir: u32,
    pub(crate) name: Box<str>,
}

#[derive(Debug)]
pub(crate) struct Tree {
    pub(crate) root: PathBuf,
    /// The scanned folder is node 0; a child always comes after its parent.
    pub(crate) nodes: Vec<Node>,
    /// Biggest first.
    pub(crate) exts: Vec<ExtStat>,
    /// Biggest first.
    pub(crate) top: Vec<FileHit>,
    /// Biggest first.
    pub(crate) by_ext: HashMap<String, Vec<FileHit>>,
    pub(crate) took: Duration,
}

/// The extension of a file name as counted: lower case, no dot; `.gitignore` has none.
pub(crate) fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => name[at + 1..].to_lowercase(),
        _ => String::new(),
    }
}

impl Tree {
    /// Where node `id` is.
    pub(crate) fn path(&self, id: u32) -> PathBuf {
        let mut names = Vec::new();
        let mut at = id;
        while at != 0 && at != NO_PARENT {
            let node = &self.nodes[at as usize];
            names.push(&*node.name);
            at = node.parent;
        }
        let mut path = self.root.clone();
        for name in names.into_iter().rev() {
            path.push(name);
        }
        path
    }

    /// The node of the folder at `path`, if it is in the scan.
    pub(crate) fn find(&self, path: &Path) -> Option<u32> {
        let rest = path.strip_prefix(&self.root).ok()?;
        let mut at = 0u32;
        for part in rest.components() {
            let name = part.as_os_str().to_string_lossy();
            at = *self.nodes[at as usize]
                .children
                .iter()
                .find(|&&c| self.nodes[c as usize].name.eq_ignore_ascii_case(&name))?;
        }
        Some(at)
    }

    /// Takes `bytes` and `files` off `id` and every folder above it.
    fn shrink(&mut self, mut id: u32, bytes: u64, files: u64, folders: u64) {
        while id != NO_PARENT {
            let node = &mut self.nodes[id as usize];
            node.bytes = node.bytes.saturating_sub(bytes);
            node.files = node.files.saturating_sub(files);
            node.folders = node.folders.saturating_sub(folders);
            id = node.parent;
        }
    }

    /// `path` was deleted: the scan forgets it. A file's size is `bytes`.
    pub(crate) fn remove(&mut self, path: &Path, bytes: u64) {
        if let Some(id) = self.find(path).filter(|&id| id != 0) {
            let node = self.nodes[id as usize].clone();
            let parent = node.parent;
            self.shrink(parent, node.bytes, node.files, node.folders + 1);
            self.nodes[parent as usize].children.retain(|&c| c != id);
            let gone = |hit: &FileHit, tree: &Self| {
                let mut at = hit.dir;
                while at != NO_PARENT {
                    if at == id {
                        return true;
                    }
                    at = tree.nodes[at as usize].parent;
                }
                false
            };
            let top: Vec<FileHit> = self
                .top
                .iter()
                .filter(|h| !gone(h, self))
                .cloned()
                .collect();
            self.top = top;
            let mut by_ext = std::mem::take(&mut self.by_ext);
            for hits in by_ext.values_mut() {
                hits.retain(|h| !gone(h, self));
            }
            self.by_ext = by_ext;
            return;
        }
        let (Some(dir), Some(name)) = (
            path.parent().and_then(|p| self.find(p)),
            path.file_name().map(|n| n.to_string_lossy().into_owned()),
        ) else {
            return;
        };
        let node = &mut self.nodes[dir as usize];
        node.own_bytes = node.own_bytes.saturating_sub(bytes);
        node.own_files = node.own_files.saturating_sub(1);
        node.top_files.retain(|(n, _)| **n != *name);
        self.shrink(dir, bytes, 1, 0);
        let ext = ext_of(&name);
        if let Some(stat) = self.exts.iter_mut().find(|s| s.ext == ext) {
            stat.bytes = stat.bytes.saturating_sub(bytes);
            stat.files = stat.files.saturating_sub(1);
        }
        let not_it = |h: &FileHit| !(h.dir == dir && *h.name == *name);
        self.top.retain(not_it);
        if let Some(hits) = self.by_ext.get_mut(&ext) {
            hits.retain(not_it);
        }
    }
}

/// What a worker found in one folder.
struct Listing {
    id: u32,
    files: Vec<(Box<str>, u64)>,
    dirs: Vec<(Box<str>, PathBuf, Option<SystemTime>)>,
    denied: bool,
}

fn read(id: u32, dir: &Path) -> Listing {
    let mut listing = Listing {
        id,
        files: Vec::new(),
        dirs: Vec::new(),
        denied: false,
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        listing.denied = true;
        return listing;
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Links and junctions: their room is counted where they point.
        if kind.is_symlink() {
            continue;
        }
        let name: Box<str> = entry.file_name().to_string_lossy().into();
        if kind.is_dir() {
            let modified = entry.metadata().ok().and_then(|m| m.modified().ok());
            listing.dirs.push((name, entry.path(), modified));
        } else {
            let len = entry.metadata().map_or(0, |m| m.len());
            listing.files.push((name, len));
        }
    }
    listing
}

/// Keeps the `cap` biggest.
fn keep(heap: &mut BinaryHeap<Reverse<FileHit>>, hit: FileHit, cap: usize) {
    if heap.len() < cap {
        heap.push(Reverse(hit));
    } else if heap
        .peek()
        .is_some_and(|Reverse(least)| hit.bytes > least.bytes)
    {
        heap.pop();
        heap.push(Reverse(hit));
    }
}

fn biggest_first(heap: BinaryHeap<Reverse<FileHit>>) -> Vec<FileHit> {
    let mut hits: Vec<FileHit> = heap.into_iter().map(|Reverse(h)| h).collect();
    hits.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    hits
}

/// Scans `root` on `threads` threads. `progress` hears (files, bytes) now and then. `None` when
/// stopped.
#[expect(
    clippy::too_many_lines,
    reason = "The workers, then the listings gathered, then the sizes added up"
)]
pub(crate) fn scan(
    root: &Path,
    threads: usize,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> Option<Tree> {
    let started = Instant::now();
    let modified = std::fs::metadata(root).ok().and_then(|m| m.modified().ok());
    let mut nodes = vec![Node {
        name: root.display().to_string().into(),
        parent: NO_PARENT,
        bytes: 0,
        files: 0,
        folders: 0,
        own_bytes: 0,
        own_files: 0,
        modified,
        children: Vec::new(),
        top_files: Vec::new(),
        denied: false,
    }];
    let mut exts: HashMap<String, (u64, u64)> = HashMap::new();
    let mut top = BinaryHeap::new();
    let mut by_ext: HashMap<String, BinaryHeap<Reverse<FileHit>>> = HashMap::new();
    let (jobs_tx, jobs_rx) = flume::unbounded::<(u32, PathBuf)>();
    let (done_tx, done_rx) = flume::unbounded::<Listing>();
    let (mut files_seen, mut bytes_seen, mut told) = (0u64, 0u64, 0u64);
    let stopped = std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            let jobs = jobs_rx.clone();
            let done = done_tx.clone();
            scope.spawn(move || {
                while let Ok((id, dir)) = jobs.recv() {
                    if cancel.load(Ordering::Relaxed) {
                        continue;
                    }
                    if done.send(read(id, &dir)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(done_tx);
        let _ = jobs_tx.send((0, root.to_path_buf()));
        let mut pending = 1usize;
        while pending > 0 {
            if cancel.load(Ordering::Relaxed) {
                drop(jobs_tx);
                return true;
            }
            let Ok(listing) = done_rx.recv_timeout(Duration::from_millis(200)) else {
                continue;
            };
            pending -= 1;
            let id = listing.id;
            let node = &mut nodes[id as usize];
            node.denied = listing.denied;
            node.own_files = listing.files.len() as u64;
            let mut own_top: Vec<(Box<str>, u64)> = Vec::new();
            for (name, len) in listing.files {
                node.own_bytes += len;
                files_seen += 1;
                bytes_seen += len;
                if len > 0 {
                    own_top.push((name.clone(), len));
                }
                let ext = ext_of(&name);
                let stat = exts.entry(ext.clone()).or_default();
                stat.0 += len;
                stat.1 += 1;
                let hit = FileHit {
                    bytes: len,
                    dir: id,
                    name,
                };
                if top.len() < TOP_FILES
                    || top
                        .peek()
                        .is_some_and(|Reverse(l): &Reverse<FileHit>| len > l.bytes)
                {
                    keep(&mut top, hit.clone(), TOP_FILES);
                }
                keep(by_ext.entry(ext).or_default(), hit, TOP_PER_EXT);
            }
            if own_top.len() > TOP_OWN_FILES {
                own_top.select_nth_unstable_by(TOP_OWN_FILES, |a, b| b.1.cmp(&a.1));
                own_top.truncate(TOP_OWN_FILES);
            }
            own_top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            node.top_files = own_top;
            for (name, path, modified) in listing.dirs {
                let child = u32::try_from(nodes.len()).unwrap_or(NO_PARENT - 1);
                nodes.push(Node {
                    name,
                    parent: id,
                    bytes: 0,
                    files: 0,
                    folders: 0,
                    own_bytes: 0,
                    own_files: 0,
                    modified,
                    children: Vec::new(),
                    top_files: Vec::new(),
                    denied: false,
                });
                nodes[id as usize].children.push(child);
                pending += 1;
                let _ = jobs_tx.send((child, path));
            }
            if files_seen >= told + 20_000 {
                told = files_seen;
                progress(files_seen, bytes_seen);
            }
        }
        drop(jobs_tx);
        false
    });
    if stopped {
        return None;
    }
    // Sizes bottom up: a child always comes after its parent.
    for id in (0..nodes.len()).rev() {
        let node = &mut nodes[id];
        node.bytes += node.own_bytes;
        node.files += node.own_files;
        let (bytes, files, folders, parent) = (node.bytes, node.files, node.folders, node.parent);
        if parent != NO_PARENT {
            let up = &mut nodes[parent as usize];
            up.bytes += bytes;
            up.files += files;
            up.folders += folders + 1;
        }
    }
    let sizes: Vec<u64> = nodes.iter().map(|n| n.bytes).collect();
    for node in &mut nodes {
        node.children.sort_by_key(|&c| Reverse(sizes[c as usize]));
    }
    let mut exts: Vec<ExtStat> = exts
        .into_iter()
        .map(|(ext, (bytes, files))| ExtStat { ext, bytes, files })
        .collect();
    exts.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.ext.cmp(&b.ext)));
    Some(Tree {
        root: root.to_path_buf(),
        nodes,
        exts,
        top: biggest_first(top),
        by_ext: by_ext
            .into_iter()
            .map(|(ext, heap)| (ext, biggest_first(heap)))
            .collect(),
        took: started.elapsed(),
    })
}

/// The files directly in `dir`, biggest first. For a folder opened in the tree.
pub(crate) fn own_files(dir: &Path) -> Vec<(String, u64, Option<SystemTime>)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, u64, Option<SystemTime>)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|k| !k.is_dir() && !k.is_symlink()))
        .map(|e| {
            let meta = e.metadata().ok();
            (
                e.file_name().to_string_lossy().into_owned(),
                meta.as_ref().map_or(0, std::fs::Metadata::len),
                meta.and_then(|m| m.modified().ok()),
            )
        })
        .collect();
    files.sort_by_key(|f| Reverse(f.1));
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (tempfile::TempDir, Tree) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a").join("deep")).unwrap();
        std::fs::create_dir(root.join("b")).unwrap();
        std::fs::write(root.join("a").join("deep").join("big.dll"), vec![0u8; 9000]).unwrap();
        std::fs::write(root.join("a").join("x.dll"), vec![0u8; 1000]).unwrap();
        std::fs::write(root.join("b").join("pic.JPG"), vec![0u8; 500]).unwrap();
        std::fs::write(root.join("note"), vec![0u8; 10]).unwrap();
        let tree = scan(root, 3, &AtomicBool::new(false), &|_, _| {}).unwrap();
        (dir, tree)
    }

    #[test]
    fn folders_add_up_and_the_biggest_come_first() {
        let (dir, tree) = sample();
        let root = &tree.nodes[0];
        assert_eq!(root.bytes, 10_510);
        assert_eq!(root.files, 4);
        assert_eq!(root.folders, 3);
        assert_eq!(root.own_files, 1);
        let first = root.children[0];
        assert_eq!(&*tree.nodes[first as usize].name, "a");
        assert_eq!(tree.nodes[first as usize].bytes, 10_000);
        let deep = tree.find(&dir.path().join("a").join("deep")).unwrap();
        assert_eq!(tree.path(deep), dir.path().join("a").join("deep"));
    }

    #[test]
    fn extensions_and_the_biggest_files_are_counted() {
        let (_dir, tree) = sample();
        assert_eq!(
            tree.exts[0],
            ExtStat {
                ext: "dll".into(),
                bytes: 10_000,
                files: 2
            }
        );
        assert!(tree.exts.iter().any(|e| e.ext == "jpg" && e.files == 1));
        assert!(tree.exts.iter().any(|e| e.ext.is_empty() && e.files == 1));
        assert_eq!(&*tree.top[0].name, "big.dll");
        assert_eq!(tree.by_ext["dll"].len(), 2);
    }

    #[test]
    fn a_deleted_item_leaves_the_counts() {
        let (dir, mut tree) = sample();
        tree.remove(&dir.path().join("a").join("x.dll"), 1000);
        assert_eq!(tree.nodes[0].bytes, 9510);
        assert_eq!(tree.by_ext["dll"].len(), 1);
        tree.remove(&dir.path().join("a"), 0);
        assert_eq!(tree.nodes[0].bytes, 510);
        assert_eq!(tree.nodes[0].folders, 1);
        assert!(tree.top.iter().all(|h| &*h.name != "big.dll"));
    }

    #[test]
    fn names_without_a_dot_have_no_extension() {
        assert_eq!(ext_of("a.TXT"), "txt");
        assert_eq!(ext_of(".gitignore"), "");
        assert_eq!(ext_of("README"), "");
        assert_eq!(ext_of("trailing."), "");
    }
}
