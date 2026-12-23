//! QHFileManager: background pictures out of a folder. Settings › Appearance › Background image
//! picks the folder and how often another picture, chosen at random, takes over; "Next background"
//! in the menu of a folder's empty space changes it at once.
//!
//! The next picture is decoded before it takes over, so the list never shows an empty background
//! in between, and one that can't be read is passed over. The one it replaces is freed: GPUI
//! keeps every picture it decoded, at full size, until it is told otherwise.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arke_core::Fs;
use gpui::{App, Global, ImgResourceLoader, Resource};

use crate::settings::SettingsStore;

/// How often another picture takes over, in minutes (0: only by hand).
pub(crate) const EVERY: [u32; 9] = [0, 1, 5, 10, 30, 60, 180, 360, 1440];

/// Pictures tried before giving up, when they can't be read.
const TRIES: usize = 5;
/// How often a picture being decoded is looked at, and how many times.
const LOOK: Duration = Duration::from_millis(100);
const LOOKS: u32 = 300;

/// Whose background changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    /// The left pane's, or the only one.
    Left,
    /// The right pane's: a picture of its own from then on.
    Right,
    /// Each pane's, a different one for each.
    Both,
}

#[derive(Default)]
pub(crate) struct Rotation {
    fs: Option<Arc<dyn Fs>>,
    /// The folder and minutes the running clock is for.
    follows: (Option<PathBuf>, u32),
    /// Bumped when the clock starts over: an older one ends.
    clock: u64,
    /// A picture is being chosen and decoded.
    busy: bool,
    /// The folder had no picture the last time one was looked for.
    empty: bool,
}

impl Global for Rotation {}

fn state(cx: &mut App) -> &mut Rotation {
    cx.default_global::<Rotation>()
}

/// Follows the settings: the clock, and a first picture when a folder is chosen.
pub(crate) fn init(fs: Arc<dyn Fs>, cx: &mut App) {
    let store = SettingsStore::global(cx);
    let follows = wanted(cx);
    let q = state(cx);
    q.fs = Some(fs);
    q.follows = follows;
    start_clock(cx);
    cx.observe(&store, |_, cx| follow(cx)).detach();
}

fn wanted(cx: &mut App) -> (Option<PathBuf>, u32) {
    let store = SettingsStore::global(cx);
    let s = &store.read(cx).settings;
    (s.background_folder.clone(), s.background_minutes)
}

fn follow(cx: &mut App) {
    let now = wanted(cx);
    if state(cx).follows == now {
        return;
    }
    let before = std::mem::replace(&mut state(cx).follows, now.clone());
    state(cx).empty = false;
    if now.0.is_some() && now.0 != before.0 {
        next(Side::Both, cx);
    }
    start_clock(cx);
}

/// Whether the chosen folder had no picture to show.
pub(crate) fn folder_empty(cx: &App) -> bool {
    cx.try_global::<Rotation>().is_some_and(|q| q.empty)
}

/// Seconds until the next change, the last one having been at `last` (Unix seconds). A last
/// change in the future means the clock was set back.
fn due_in(last: Option<u64>, now: u64, minutes: u32) -> u64 {
    let every = u64::from(minutes) * 60;
    match last {
        Some(at) if at <= now => every.saturating_sub(now - at),
        _ => every,
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The clock that changes the picture. Nothing runs without a folder or an interval, and with no
/// window open a change waits for the next round.
fn start_clock(cx: &mut App) {
    let q = state(cx);
    q.clock += 1;
    let clock = q.clock;
    let (Some(_), minutes @ 1..) = q.follows else {
        return;
    };
    let last = SettingsStore::global(cx)
        .read(cx)
        .settings
        .background_changed;
    let first = Duration::from_secs(due_in(last, unix_now(), minutes).max(5));
    cx.spawn(async move |cx| {
        let mut wait = first;
        loop {
            cx.background_executor().timer(wait).await;
            let on = cx.update(|cx| {
                if state(cx).clock != clock {
                    return false;
                }
                if !cx.windows().is_empty() {
                    next(Side::Both, cx);
                }
                true
            });
            if !on {
                break;
            }
            wait = Duration::from_mins(u64::from(minutes));
        }
    })
    .detach();
}

/// Another picture of the folder, at random, for `side`. Does nothing without a folder, or while
/// one is on its way.
pub(crate) fn next(side: Side, cx: &mut App) {
    let q = state(cx);
    let (Some(fs), Some(folder), false) = (q.fs.clone(), q.follows.0.clone(), q.busy) else {
        return;
    };
    q.busy = true;
    let (tx, rx) = flume::bounded(1);
    let from = folder.clone();
    crate::explorer::spawn_thread("backdrop-folder", move || {
        let _ = tx.send(pictures(&*fs, &from));
    });
    cx.spawn(async move |cx| {
        let found = rx.recv_async().await.unwrap_or_default();
        cx.update(|cx| state(cx).empty = found.is_empty());
        if found.is_empty() {
            log::info!("backdrop: no picture in {}", folder.display());
        }
        let mut seed = seed();
        for &right in sides(side) {
            let mut passed: Vec<PathBuf> = Vec::new();
            for _ in 0..TRIES {
                let shown = cx.update(shown);
                let Some(path) = choose(&found, &shown, &passed, &mut seed) else {
                    break;
                };
                if decoded(&path, cx).await {
                    cx.update(|cx| show(path, right, &folder, cx));
                    break;
                }
                passed.push(path);
            }
        }
        cx.update(|cx| state(cx).busy = false);
    })
    .detach();
}

/// Which backgrounds `side` stands for: `true` for the right pane's own.
const fn sides(side: Side) -> &'static [bool] {
    match side {
        Side::Left => &[false],
        Side::Right => &[true],
        Side::Both => &[false, true],
    }
}

/// The backgrounds in use.
fn shown(cx: &mut App) -> Vec<PathBuf> {
    let store = SettingsStore::global(cx);
    let s = &store.read(cx).settings;
    [&s.background_image, &s.background_image_right]
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

/// The pictures right in `folder`. Reads the disk: background thread.
fn pictures(fs: &dyn Fs, folder: &Path) -> Vec<PathBuf> {
    match fs.read_dir(folder) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter(|e| !e.is_dir_like() && is_picture(&e.name))
            .map(|e| folder.join(&*e.name))
            .collect(),
        Err(err) => {
            log::warn!("backdrop: can't read {}: {err}", folder.display());
            Vec::new()
        }
    }
}

/// Images usable as a background (formats gpui can draw).
pub(crate) fn is_picture(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "bmp", "gif", "webp"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9e37_79b9, |d| d.as_nanos() as u64)
        | 1
}

/// One of `from` at random (xorshift), not one shown now or passed over.
fn choose(
    from: &[PathBuf],
    shown: &[PathBuf],
    passed: &[PathBuf],
    seed: &mut u64,
) -> Option<PathBuf> {
    let free: Vec<&PathBuf> = from
        .iter()
        .filter(|p| !shown.contains(p) && !passed.contains(p))
        .collect();
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    let at = usize::try_from(*seed % free.len().max(1) as u64).unwrap_or(0);
    free.get(at).map(|p| (*p).clone())
}

/// Decodes `path` where the list will look for it; `false` if it can't be read.
async fn decoded(path: &Path, cx: &mut gpui::AsyncApp) -> bool {
    let source = Resource::Path(Arc::from(path));
    for _ in 0..LOOKS {
        match cx.update(|cx| cx.fetch_asset::<ImgResourceLoader>(&source)) {
            Some(Ok(_)) => return true,
            Some(Err(err)) => {
                log::info!("backdrop: {} can't be shown: {err}", path.display());
                break;
            }
            None => cx.background_executor().timer(LOOK).await,
        }
    }
    cx.update(|cx| cx.remove_asset::<ImgResourceLoader>(&source));
    false
}

/// `path` takes over, unless the folder changed meanwhile, and the picture it replaces is freed.
fn show(path: PathBuf, right: bool, folder: &Path, cx: &mut App) {
    if state(cx).follows.0.as_deref() != Some(folder) {
        cx.remove_asset::<ImgResourceLoader>(&Resource::Path(Arc::from(path)));
        return;
    }
    let before = shown(cx);
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |s| {
                let image = Some(path);
                if right {
                    s.background_image_right = image;
                } else {
                    s.background_image = image;
                }
                s.background_changed = Some(unix_now());
            },
            cx,
        );
    });
    let after = shown(cx);
    for old in before.iter().filter(|p| !after.contains(p)) {
        let source = Resource::Path(Arc::from(old.as_path()));
        let image = cx.fetch_asset::<ImgResourceLoader>(&source);
        cx.remove_asset::<ImgResourceLoader>(&source);
        if let Some(Ok(image)) = image {
            crate::media::drop_image_later(image, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    /// Never the picture that is there already, nor one that couldn't be read; every other one
    /// comes up.
    #[test]
    fn the_next_picture_is_another_one() {
        let all = paths(&["a.png", "b.png", "c.png", "d.png"]);
        let (shown, passed) = (paths(&["a.png"]), paths(&["d.png"]));
        let mut seed = 7;
        let mut came = std::collections::BTreeSet::new();
        for _ in 0..100 {
            came.insert(choose(&all, &shown, &passed, &mut seed).unwrap());
        }
        assert_eq!(
            came.into_iter().collect::<Vec<_>>(),
            paths(&["b.png", "c.png"])
        );
        assert_eq!(choose(&all[..1], &shown, &[], &mut seed), None);
        assert_eq!(choose(&[], &[], &[], &mut seed), None);
    }

    /// The interval goes on across restarts.
    #[test]
    fn the_interval_counts_from_the_last_change() {
        assert_eq!(due_in(None, 1_000, 10), 600);
        assert_eq!(due_in(Some(900), 1_000, 10), 500);
        assert_eq!(due_in(Some(0), 10_000, 10), 0);
        assert_eq!(due_in(Some(5_000), 1_000, 10), 600, "clock set back");
    }

    #[test]
    fn only_pictures_count() {
        assert!(is_picture("a.JPG") && is_picture("b.webp"));
        assert!(!is_picture("a.txt") && !is_picture("png"));
    }
}
