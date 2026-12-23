//! "Commander sidebar" (a setting): the places as cards, like a two-pane file manager's side
//! panel: Drives (each with its used and total space and a bar), the user's folders, cloud
//! folders, the favorites, and History (the folders visited last). A row opens its folder (Ctrl:
//! a new tab, middle click: a tab behind); right click gives the folder's menu.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, MouseButton, MouseDownEvent, RenderImage, SharedString,
    Stateful, div, prelude::*, relative, svg,
};
use rust_i18n::t;

use super::{Sidebar, SidebarEvent, place_icon};
use crate::assets::Icon;
use crate::media::MediaKey;
use crate::settings::SettingsStore;
use crate::shell::PlaceKind;
use crate::theme;

/// Folders listed under History.
const HISTORY_MAX: usize = 10;

/// One row of a card.
struct CardRow {
    path: PathBuf,
    label: SharedString,
    icon: Icon,
    /// A drive's (free, total) bytes, drawn as "used / total" and a bar.
    space: Option<(u64, u64)>,
}

impl Sidebar {
    /// The places as cards, in place of the tree (with "Commander sidebar" on).
    pub(super) fn render_commander(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let column = div()
            .id("commander-sidebar")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .px(theme::s_8())
            .py(theme::s_4());
        let Some(view) = self.props.view.clone() else {
            return column;
        };
        let places = std::sync::Arc::clone(&view.read(cx).places);
        let here = self.here(cx);
        let mut drives = Vec::new();
        let mut folders = Vec::new();
        let mut clouds = Vec::new();
        for place in places.iter() {
            let row = CardRow {
                path: place.path.clone(),
                label: place.label.clone().into(),
                icon: place_icon(place.kind),
                space: match place.kind {
                    PlaceKind::Drive { space, .. } => space,
                    _ => None,
                },
            };
            match place.kind {
                PlaceKind::Drive { .. } | PlaceKind::Wsl | PlaceKind::Phone => drives.push(row),
                PlaceKind::Folder(_) => folders.push(row),
                PlaceKind::Cloud => clouds.push(row),
            }
        }
        let favorites: Vec<CardRow> = {
            let settings = &SettingsStore::global(cx).read(cx).settings;
            let pinned = settings.pinned.clone();
            self.favorites(cx)
                .into_iter()
                .map(|(path, label, icon)| CardRow {
                    path,
                    label: label.into(),
                    icon,
                    space: None,
                })
                .chain(pinned.into_iter().map(|path| CardRow {
                    label: folder_name(&path),
                    path,
                    icon: Icon::Folder,
                    space: None,
                }))
                .collect()
        };
        let history: Vec<CardRow> = SettingsStore::global(cx)
            .read(cx)
            .settings
            .recent
            .iter()
            .take(HISTORY_MAX)
            .map(|path| CardRow {
                label: folder_name(path),
                path: path.clone(),
                icon: Icon::Folder,
                space: None,
            })
            .collect();
        let icons = self.place_images(&[&drives, &folders, &clouds, &favorites, &history], cx);
        let mut icons = icons.into_iter();
        let cards = [
            (0, t!("sidebar.drives").into_owned(), drives),
            (1, t!("sidebar.this_pc").into_owned(), folders),
            (2, t!("sidebar.cloud").into_owned(), clouds),
            (3, t!("sidebar.favorites").into_owned(), favorites),
            (4, t!("sidebar.history").into_owned(), history),
        ];
        let mut column = column;
        for (key, title, rows) in cards {
            if rows.is_empty() {
                continue;
            }
            let images: Vec<_> = icons.by_ref().take(rows.len()).collect();
            column = column.child(Self::place_group(
                key,
                title,
                rows,
                images,
                here.as_deref(),
                cx,
            ));
        }
        column
    }

    fn place_group(
        key: usize,
        title: String,
        rows: Vec<CardRow>,
        images: Vec<Option<Arc<RenderImage>>>,
        here: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut card = div()
            .id(("commander-card", key))
            .flex()
            .flex_col()
            .p(theme::s_4())
            .rounded(theme::r_8())
            .bg(theme::card())
            .border_1()
            .border_color(theme::line())
            .child(
                div()
                    .px(theme::s_4())
                    .pb(theme::s_2())
                    .text_size(theme::fs_12())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(title),
            );
        for (i, (row, image)) in rows.into_iter().zip(images).enumerate() {
            let current = here.is_some_and(|h| h == row.path);
            card = card.child(Self::group_entry(key, i, row, image, current, cx));
        }
        card.into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the row, its drive bar and its three mouse handlers read top to bottom"
    )]
    fn group_entry(
        key: usize,
        i: usize,
        row: CardRow,
        image: Option<Arc<RenderImage>>,
        current: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = row.path.clone();
        let middle = row.path.clone();
        let menu = row.path.clone();
        let tip = row.path.display().to_string();
        // Its colour tag: two "CAD" of two projects are told apart.
        let label = crate::labels::mark_of(&row.path, cx);
        // Windows' own icon for the place, in its colors, as File Explorer shows it; the theme's
        // until it has loaded (or where none is read: network places).
        let icon = match image {
            Some(image) => gpui::img(image)
                .size(theme::icon())
                .flex_none()
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            None => svg()
                .path(row.icon.path())
                .size(theme::icon())
                .flex_none()
                .text_color(theme::text_muted())
                .into_any_element(),
        };
        let text = match row.space {
            Some((free, total)) if total > 0 => {
                let used = total.saturating_sub(free);
                #[expect(clippy::cast_precision_loss, reason = "a bar's length")]
                let share = (used as f64 / total as f64) as f32;
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::s_2())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(div().flex_1().min_w_0().truncate().child(row.label))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_subtle())
                                    .child(used_of_total(used, total)),
                            ),
                    )
                    .child(
                        div()
                            .h(theme::scaled_px(3.))
                            .rounded(theme::R_FULL)
                            .bg(theme::line())
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(share))
                                    .rounded(theme::R_FULL)
                                    .bg(theme::usage_fill(share)),
                            ),
                    )
            }
            _ => div().flex_1().min_w_0().truncate().child(row.label),
        };
        div()
            .id(("commander-row", key * 1000 + i))
            .min_h(theme::h_row_side())
            .py(theme::s_2())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .px(theme::s_4())
            .rounded(theme::r_4())
            .cursor_pointer()
            .when(current, |d| d.bg(theme::selection()))
            .when(!current, |d| d.hover(|s| s.bg(theme::wash())))
            .tooltip(move |_, cx| {
                cx.new(|_| crate::workspace::Tooltip(tip.clone().into()))
                    .into()
            })
            .child(icon)
            .children(label.map(|mark| mark.bar(theme::s_12(), theme::s_12())))
            .child(text)
            .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                cx.emit(SidebarEvent::Open {
                    path: open.clone(),
                    modifiers: e.modifiers(),
                });
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                    cx.emit(SidebarEvent::OpenMiddle {
                        path: middle.clone(),
                        modifiers: e.modifiers,
                    });
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(SidebarEvent::FolderMenu {
                        path: menu.clone(),
                        depth: 1,
                        favorite: false,
                        position: e.position,
                    });
                }),
            )
            .into_any_element()
    }
}

impl Sidebar {
    /// Windows' icon of each row's place, in the order of `groups`: asked of the media cache
    /// each frame the cards draw (so it keeps them); `None` while loading and where no icon is
    /// read (not on a local disk).
    fn place_images(
        &self,
        groups: &[&Vec<CardRow>],
        cx: &mut Context<Self>,
    ) -> Vec<Option<Arc<RenderImage>>> {
        let count = groups.iter().map(|g| g.len()).sum();
        let Some(view) = self.props.view.clone() else {
            return vec![None; count];
        };
        let media = view.read(cx).media.clone();
        let px = self.favorite_icon_px(theme::icon());
        let keys: Vec<Option<MediaKey>> = media.update(cx, |m, _| {
            groups
                .iter()
                .flat_map(|g| g.iter())
                .map(|row| {
                    m.media_allowed(&row.path)
                        .then(|| MediaKey::place_icon(row.path.clone(), px))
                })
                .collect()
        });
        let workspace = self.workspace.entity_id();
        let wanted: Vec<MediaKey> = keys.iter().flatten().cloned().collect();
        media.update(cx, |m, cx| m.want(workspace, wanted, cx));
        let store = media.read(cx);
        keys.iter()
            .map(|key| key.as_ref().and_then(|key| store.get(key)))
            .collect()
    }
}

/// A folder's name, or the whole path for a drive root.
fn folder_name(path: &std::path::Path) -> SharedString {
    path.file_name().map_or_else(
        || path.display().to_string().into(),
        |n| n.to_string_lossy().into_owned().into(),
    )
}

/// "146 / 438 GB" (binary units, as Windows shows them); terabytes from 1000 GB.
fn used_of_total(used: u64, total: u64) -> String {
    const GB: f64 = 1024. * 1024. * 1024.;
    #[expect(clippy::cast_precision_loss, reason = "sizes shown rounded")]
    let (used, total) = (used as f64 / GB, total as f64 / GB);
    if total >= 1000. {
        format!("{:.1} / {:.1} TB", used / 1024., total / 1024.)
    } else {
        format!("{used:.0} / {total:.0} GB")
    }
}

#[cfg(test)]
mod tests {
    use super::used_of_total;

    #[test]
    fn space_reads_as_used_of_total() {
        let gb = 1024 * 1024 * 1024;
        assert_eq!(used_of_total(146 * gb, 438 * gb), "146 / 438 GB");
        assert_eq!(used_of_total(512 * gb, 2048 * gb), "0.5 / 2.0 TB");
    }
}
