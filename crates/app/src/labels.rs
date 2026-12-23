//! QHFileManager: colour tags ("Kiến trúc" orange, "Kết cấu" blue…) given to folders, to tell
//! apart folders of the same name in two projects.
//!
//! A tag belongs to a folder, and the folders inside follow it unless they have one of their own
//! (or none on purpose). It shows wherever the folder does: its tab, the path bar, the sidebar
//! and the list. Tags are kept in the settings of this PC only; nothing is written to the folders,
//! so a network folder looks the same to everyone else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{App, Div, Rgba, SharedString, div, prelude::*};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::place_names::key;
use crate::settings::{Settings, SettingsStore};
use crate::theme;

/// The colours a tag can have (0xRRGGBB), told apart on light and dark.
pub(crate) const PALETTE: [u32; 10] = [
    0xD8_5A_30, 0x37_8A_DD, 0x63_99_22, 0x7F_77_DD, 0xD4_53_7E, 0xE2_4B_4A, 0xE0_A0_1B, 0x1D_9E_75,
    0x17_A2_B8, 0x88_87_80,
];

/// The id of "no tag" in [`Settings::labeled_folders`]: a folder inside a tagged one that has none.
const NONE: u32 = 0;

/// One tag.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Label {
    /// From 1; a folder keeps its tag by it, whatever the tag is called.
    pub(crate) id: u32,
    /// Empty for one that came with the app and wasn't renamed: named in the app's language.
    pub(crate) name: String,
    /// 0xRRGGBB.
    pub(crate) color: u32,
}

impl Label {
    /// What the tag that came with the app under `id` is called.
    fn built_in(id: u32) -> Option<String> {
        let name = match id {
            1 => t!("labels.architecture"),
            2 => t!("labels.structure"),
            3 => t!("labels.mep"),
            4 => t!("labels.issued"),
            _ => return None,
        };
        Some(name.into_owned())
    }

    /// Its name as shown.
    pub(crate) fn shown(&self) -> String {
        if self.name.is_empty() {
            Self::built_in(self.id).unwrap_or_else(|| t!("labels.name").into_owned())
        } else {
            self.name.clone()
        }
    }

    /// `typed` as its name is saved: nothing for its built-in name, which follows the language.
    pub(crate) fn named(mut self, typed: &str) -> Self {
        let typed = typed.trim();
        self.name = if Self::built_in(self.id).as_deref() == Some(typed) {
            String::new()
        } else {
            typed.to_owned()
        };
        self
    }
}

/// The tags the app comes with.
pub(crate) fn defaults() -> Vec<Label> {
    (1..)
        .zip(&PALETTE[..4])
        .map(|(id, &color)| Label {
            id,
            name: String::new(),
            color,
        })
        .collect()
}

/// The tag of each tagged folder (its [`Label::id`]), by [`key`].
pub(crate) type Labeled = BTreeMap<String, u32>;

impl Settings {
    fn label(&self, id: u32) -> Option<&Label> {
        self.folder_labels
            .iter()
            .find(|label| label.id == id && id != NONE)
    }

    /// The tag `path` was given itself.
    pub(crate) fn own_label(&self, path: &Path) -> Option<&Label> {
        if self.labeled_folders.is_empty() {
            return None;
        }
        self.label(*self.labeled_folders.get(&key(path))?)
    }

    /// The tag `path` shows: its own, or the nearest one of the folders it is in.
    pub(crate) fn label_of(&self, path: &Path) -> Option<&Label> {
        if self.labeled_folders.is_empty() {
            return None;
        }
        for folder in path.ancestors() {
            match self.labeled_folders.get(&key(folder)) {
                Some(&NONE) => return None,
                // A tag that was deleted is as good as none given.
                Some(&id) => {
                    if let Some(label) = self.label(id) {
                        return Some(label);
                    }
                }
                None => {}
            }
        }
        None
    }

    /// Gives `path` the tag `id`, or takes its tag off: then it shows none, also where the folder
    /// it is in has one.
    pub(crate) fn set_label(&mut self, path: &Path, id: Option<u32>) {
        self.labeled_folders.remove(&key(path));
        let kept = match id {
            Some(id) => id,
            None if self.label_of(path).is_some() => NONE,
            None => return,
        };
        self.labeled_folders.insert(key(path), kept);
    }

    /// Saves the tags as edited; the folders of the ones taken out lose theirs.
    pub(crate) fn set_labels(&mut self, labels: Vec<Label>) {
        self.folder_labels = labels;
        let ids: Vec<u32> = self.folder_labels.iter().map(|label| label.id).collect();
        self.labeled_folders
            .retain(|_, id| *id == NONE || ids.contains(id));
    }

    /// Arke renamed these folders: their tags, and the ones inside, go along.
    pub(crate) fn labels_follow(&mut self, renames: &crate::workspace::Renames) {
        let moved: Vec<(String, PathBuf)> = self
            .labeled_folders
            .keys()
            .filter_map(|old| Some((old.clone(), renames.rebased(Path::new(old))?)))
            .collect();
        // All taken out first: one may take the name another gave up.
        let ids: Vec<Option<u32>> = moved
            .iter()
            .map(|(old, _)| self.labeled_folders.remove(old))
            .collect();
        for ((_, new), id) in moved.iter().zip(ids) {
            if let Some(id) = id {
                self.labeled_folders.insert(key(new), id);
            }
        }
    }
}

/// A tag as drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) name: SharedString,
    color: u32,
}

impl From<&Label> for Mark {
    fn from(label: &Label) -> Self {
        Self {
            name: label.shown().into(),
            color: label.color,
        }
    }
}

impl Mark {
    pub(crate) fn ink(&self) -> Rgba {
        gpui::rgb(self.color)
    }

    /// The colour as a wash, under text.
    pub(crate) fn wash(&self) -> Rgba {
        Rgba {
            a: 0.18,
            ..self.ink()
        }
    }

    /// The tag's bar, upright beside a folder's icon.
    pub(crate) fn stripe(&self) -> Div {
        div()
            .debug_selector({
                let name = self.name.clone();
                move || format!("label-bar:{name}")
            })
            .flex_none()
            .w(theme::scaled_px(3.))
            .h(theme::scaled_px(14.))
            .rounded(theme::R_FULL)
            .bg(self.ink())
    }

    /// [`Self::stripe`] between the icon and the name of a row whose items are `gap` apart, in the
    /// middle of the `room` seen between the two. It takes none itself: the names of the rows stay
    /// in line, tagged or not.
    pub(crate) fn bar(&self, gap: gpui::Pixels, room: gpui::Pixels) -> Div {
        let thick = theme::scaled_px(3.);
        let left = ((room - thick) / 2.).floor() - gap;
        self.stripe().ml(left).mr(-(left + thick + gap))
    }

    /// The tag's name on its colour, beside a tab's title.
    pub(crate) fn chip(&self) -> Div {
        div()
            .flex_none()
            .max_w(theme::scaled_px(84.))
            .px(theme::s_4())
            .rounded(theme::r_4())
            .bg(self.wash())
            .text_size(theme::fs_12())
            .text_color(theme::text())
            .truncate()
            .child(self.name.clone())
    }
}

/// The tag `path` shows, its own or inherited.
pub(crate) fn mark_of(path: &Path, cx: &App) -> Option<Mark> {
    let store = SettingsStore::try_global(cx)?;
    store.read(cx).settings.label_of(path).map(Mark::from)
}

/// The tag `path` was given itself.
pub(crate) fn own_mark(path: &Path, cx: &App) -> Option<Mark> {
    let store = SettingsStore::try_global(cx)?;
    store.read(cx).settings.own_label(path).map(Mark::from)
}

/// The marks of `paths` (`None`: no folder), empty when nothing is tagged. A search shows what is
/// found with the tag it inherits where that isn't the one of the folder searched, `root`.
pub(crate) fn marks_in(
    root: Option<&Path>,
    found: bool,
    paths: impl Iterator<Item = Option<PathBuf>>,
    cx: &App,
) -> Vec<Option<Mark>> {
    let Some(store) = SettingsStore::try_global(cx) else {
        return Vec::new();
    };
    let settings = &store.read(cx).settings;
    if settings.labeled_folders.is_empty() {
        return Vec::new();
    }
    let here = root.and_then(|root| settings.label_of(root));
    paths
        .map(|path| {
            let path = path?;
            let label = if found {
                settings
                    .label_of(&path)
                    .filter(|label| Some(*label) != here)
            } else {
                settings.own_label(&path)
            };
            label.map(Mark::from)
        })
        .collect()
}

/// Gives each of `paths` the tag `id`, or takes theirs off.
pub(crate) fn give(paths: &[PathBuf], id: Option<u32>, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |settings| {
                for path in paths {
                    settings.set_label(path, id);
                }
            },
            cx,
        );
    });
}

/// A row of the "Tag" submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub(crate) name: String,
    /// `None`: "Remove tag".
    pub(crate) id: Option<u32>,
    pub(crate) color: Option<u32>,
    /// It is the tag the folder shows.
    pub(crate) on: bool,
}

/// What the "Tag" submenu of `path` lists before "Manage tags…": every tag, then taking off the
/// one it shows.
pub(crate) fn choices(path: &Path, cx: &App) -> Vec<Choice> {
    let Some(store) = SettingsStore::try_global(cx) else {
        return Vec::new();
    };
    let settings = &store.read(cx).settings;
    let now = settings.label_of(path).map(|label| label.id);
    let mut rows: Vec<Choice> = settings
        .folder_labels
        .iter()
        .map(|label| Choice {
            name: label.shown(),
            id: Some(label.id),
            color: Some(label.color),
            on: now == Some(label.id),
        })
        .collect();
    if now.is_some() {
        rows.push(Choice {
            name: t!("labels.remove").into_owned(),
            id: None,
            color: None,
            on: false,
        });
    }
    rows
}

/// Tabs on different folders of the same name: what is told after each one's `titles`, the name of
/// the nearest folder above that isn't the same for all of them. `folders`: each tab's folder,
/// `None` for one that isn't compared (a page, a split tab, a tab given a name).
pub(crate) fn tell_apart(
    titles: &[SharedString],
    folders: &[Option<PathBuf>],
) -> Vec<Option<String>> {
    let above = |path: &Path, level: usize| {
        path.ancestors()
            .nth(level)?
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let mut out = vec![None; titles.len()];
    for (ix, folder) in folders.iter().enumerate() {
        let Some(folder) = folder else { continue };
        let others: Vec<&Path> = titles
            .iter()
            .zip(folders)
            .filter(|(title, _)| title.to_lowercase() == titles[ix].to_lowercase())
            .filter_map(|(_, other)| other.as_deref())
            .filter(|other| key(other) != key(folder))
            .collect();
        if others.is_empty() {
            continue;
        }
        out[ix] = (1..folder.ancestors().count()).find_map(|level| {
            let name = above(folder, level)?;
            let differs = others
                .iter()
                .any(|other| above(other, level).as_ref() != Some(&name));
            differs.then_some(name)
        });
    }
    out
}
