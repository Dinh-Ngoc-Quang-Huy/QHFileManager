//! The dialogs the window opens over its tabs: Arke's own network sign-in and connect dialog, and
//! the password of an archive being extracted (#346), asked for one archive after another when
//! several want one (#407).

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Subscription, Window};

use super::Workspace;
use super::events::reopen_path_after_sign_in;
use crate::archive_password::{ArchivePasswordDialog, ArchivePasswordEvent, PasswordAsk};
use crate::batch_rename_dialog::{BatchRenameDialog, BatchRenameEvent};
use crate::explorer::Explorer;
use crate::motion::Leaving;
use crate::net_dialog::{NetDialog, NetDialogEvent, NetDialogKind};
use crate::settings::SettingsStore;
use crate::usage_dialog::{UsageDialog, UsageEvent};

/// The window's dialogs: the network dialog and the archive password dialog while they are open,
/// and the archives waiting for theirs. Only this module opens and closes them; the window draws
/// them through [`Dialogs::net`] and [`Dialogs::archive_password`].
#[derive(Default)]
pub(super) struct Dialogs {
    /// Network login/connect dialog.
    net: Option<NetDialogSlot>,
    /// An archive's password, asked when extracting it (#346).
    archive_password: Option<ArchivePasswordSlot>,
    /// Further archives asking for their password while that dialog is open (several extracted
    /// at once, #407): asked one after another.
    password_waiting: Vec<(Entity<Explorer>, PasswordAsk)>,
    /// A cancelled network dialog fading out (it draws itself leaving).
    net_closing: Option<Leaving<Entity<NetDialog>>>,
    /// A cancelled archive password dialog fading out.
    password_closing: Option<Leaving<Entity<ArchivePasswordDialog>>>,
    /// QHFileManager: the batch rename dialog and the pane whose selection it renames.
    batch_rename: Option<(Entity<BatchRenameDialog>, Entity<Explorer>, Subscription)>,
    /// A closed batch rename dialog fading out.
    batch_rename_closing: Option<Leaving<Entity<BatchRenameDialog>>>,
    /// QHFileManager: the disk usage chart and the pane it opened from.
    usage: Option<(Entity<UsageDialog>, Entity<Explorer>, Subscription)>,
    usage_closing: Option<Leaving<Entity<UsageDialog>>>,
}

impl Dialogs {
    /// The network dialog to draw: the open one, or a cancelled one fading out.
    pub(super) fn net(&self) -> Option<Entity<NetDialog>> {
        self.net.as_ref().map_or_else(
            || self.net_closing.as_ref().map(|ghost| ghost.value.clone()),
            |slot| Some(slot.dialog.clone()),
        )
    }

    /// The archive password dialog to draw: the open one, or a cancelled one fading out.
    pub(super) fn archive_password(&self) -> Option<Entity<ArchivePasswordDialog>> {
        self.archive_password.as_ref().map_or_else(
            || {
                self.password_closing
                    .as_ref()
                    .map(|ghost| ghost.value.clone())
            },
            |slot| Some(slot.dialog.clone()),
        )
    }
}

impl Dialogs {
    /// The disk usage chart to draw: the open one, or a closed one fading out.
    pub(super) fn usage(&self) -> Option<Entity<UsageDialog>> {
        self.usage.as_ref().map_or_else(
            || self.usage_closing.as_ref().map(|ghost| ghost.value.clone()),
            |(dialog, _, _)| Some(dialog.clone()),
        )
    }

    /// The batch rename dialog to draw: the open one, or a closed one fading out.
    pub(super) fn batch_rename(&self) -> Option<Entity<BatchRenameDialog>> {
        self.batch_rename.as_ref().map_or_else(
            || {
                self.batch_rename_closing
                    .as_ref()
                    .map(|ghost| ghost.value.clone())
            },
            |(dialog, _, _)| Some(dialog.clone()),
        )
    }
}

/// Open archive password dialog, and the pane and archive it extracts.
struct ArchivePasswordSlot {
    dialog: Entity<ArchivePasswordDialog>,
    view: Entity<Explorer>,
    archive: PathBuf,
    here: bool,
    _events: Subscription,
}

/// Open network dialog, plus the tab and path to reopen after a successful login.
struct NetDialogSlot {
    dialog: Entity<NetDialog>,
    after: Option<(Entity<Explorer>, PathBuf)>,
    _events: Subscription,
}

impl Workspace {
    /// Opens Arke's network login/connect dialog.
    pub(crate) fn open_net_dialog(
        &mut self,
        kind: NetDialogKind,
        after: Option<(Entity<Explorer>, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = Arc::clone(&self.services.shell);
        let remotes = Arc::clone(&self.services.remotes);
        let dialog = cx.new(|cx| NetDialog::new(kind, shell, remotes, window, cx));
        let events = cx.subscribe_in(&dialog, window, Self::on_net_dialog);
        self.dialogs.net = Some(NetDialogSlot {
            dialog,
            after,
            _events: events,
        });
        cx.notify();
    }

    /// Asks for the password of the archive `view` is extracting; that pane then extracts with it.
    pub(super) fn ask_password(
        &mut self,
        view: &Entity<Explorer>,
        ask: &PasswordAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, ask) = (view.clone(), ask.clone());
        if self.dialogs.archive_password.is_some() {
            self.dialogs.password_waiting.push((view, ask));
            return;
        }
        let name = ask.archive.file_name().map_or_else(
            || ask.archive.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let wrong = ask.wrong;
        let dialog = cx.new(|cx| ArchivePasswordDialog::new(name, wrong, window, cx));
        let events = cx.subscribe_in(&dialog, window, Self::on_archive_password);
        self.dialogs.archive_password = Some(ArchivePasswordSlot {
            dialog,
            view,
            archive: ask.archive,
            here: ask.here,
            _events: events,
        });
        cx.notify();
    }

    /// QHFileManager: opens the batch rename dialog for `items` of `view`.
    pub(super) fn open_batch_rename(
        &mut self,
        view: &Entity<Explorer>,
        items: Vec<PathBuf>,
        dirs: Vec<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialogs.batch_rename.is_some() {
            return;
        }
        let items = items.into_iter().zip(dirs).collect();
        let shell = Arc::clone(&self.services.shell);
        let local: crate::batch_rename_dialog::LocalTime = Arc::new(move |t| shell.local_parts(t));
        let dialog = cx.new(|cx| BatchRenameDialog::new(items, local, window, cx));
        let events = cx.subscribe_in(&dialog, window, Self::on_batch_rename);
        self.dialogs.batch_rename = Some((dialog, view.clone(), events));
        cx.notify();
    }

    fn on_batch_rename(
        &mut self,
        _: &Entity<BatchRenameDialog>,
        event: &BatchRenameEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dialog, view, _)) = self.dialogs.batch_rename.take() else {
            return;
        };
        self.focus_active(window, cx);
        if let BatchRenameEvent::Submit(items, finals) = event {
            let (items, finals) = (items.clone(), finals.clone());
            view.update(cx, |v, cx| v.run_batch_renames(items, finals, cx));
        }
        Leaving::start(
            self,
            dialog,
            |this| &mut this.dialogs.batch_rename_closing,
            cx,
        );
        cx.notify();
    }

    /// QHFileManager: opens the disk usage chart of `dir` for `view`.
    pub(super) fn open_usage(
        &mut self,
        view: &Entity<Explorer>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialogs.usage.is_some() {
            return;
        }
        let shell = Arc::clone(&self.services.shell);
        let dialog = cx.new(|cx| UsageDialog::new(dir, shell, window, cx));
        let events = cx.subscribe_in(&dialog, window, Self::on_usage);
        self.dialogs.usage = Some((dialog, view.clone(), events));
        cx.notify();
    }

    fn on_usage(
        &mut self,
        _: &Entity<UsageDialog>,
        event: &UsageEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let UsageEvent::Delete(paths) = event {
            // Straight to the Recycle Bin, Ctrl+Z bringing it back, while the chart stays open.
            // Where the pane would ask first (no Recycle Bin there, or the setting to confirm),
            // the chart closes so the question can be seen.
            let Some((_, view, _)) = &self.dialogs.usage else {
                return;
            };
            let view = view.clone();
            let shell = Arc::clone(&self.services.shell);
            let asks = crate::settings::SettingsStore::global(cx)
                .read(cx)
                .settings
                .confirm_recycle
                || paths.iter().any(|p| !shell.has_recycle_bin(p));
            let paths = paths.clone();
            if !asks {
                view.update(cx, |v, cx| v.delete_dropped(paths, true, window, cx));
                return;
            }
            if let Some((dialog, _, _)) = self.dialogs.usage.take() {
                self.focus_active(window, cx);
                Leaving::start(self, dialog, |this| &mut this.dialogs.usage_closing, cx);
            }
            view.update(cx, |v, cx| v.delete_dropped(paths, true, window, cx));
            cx.notify();
            return;
        }
        let Some((dialog, view, _)) = self.dialogs.usage.take() else {
            return;
        };
        self.focus_active(window, cx);
        match event {
            UsageEvent::Open(dir) => {
                let dir = dir.clone();
                view.update(cx, |v, cx| v.navigate(dir, arke_core::NavKind::New, cx));
            }
            UsageEvent::Reveal(path) => {
                if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
                    let dir = dir.to_path_buf();
                    let name: Arc<str> = name.to_string_lossy().into();
                    view.update(cx, |v, cx| {
                        v.navigate(dir.clone(), arke_core::NavKind::New, cx);
                        v.select_in_folder(&dir, vec![name], cx);
                    });
                }
            }
            UsageEvent::Delete(_) | UsageEvent::Closed => {}
        }
        Leaving::start(self, dialog, |this| &mut this.dialogs.usage_closing, cx);
        cx.notify();
    }

    fn on_archive_password(
        &mut self,
        _: &Entity<ArchivePasswordDialog>,
        event: &ArchivePasswordEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.dialogs.archive_password.take() else {
            return;
        };
        self.focus_active(window, cx);
        match event {
            ArchivePasswordEvent::Submit(password) => {
                let password = password.clone();
                slot.view.update(cx, |v, cx| {
                    v.extract_archive(slot.archive, slot.here, Some(password), cx);
                });
            }
            ArchivePasswordEvent::Closed => {
                Leaving::start(
                    self,
                    slot.dialog,
                    |this| &mut this.dialogs.password_closing,
                    cx,
                );
            }
        }
        if !self.dialogs.password_waiting.is_empty() {
            let (view, ask) = self.dialogs.password_waiting.remove(0);
            self.ask_password(&view, &ask, window, cx);
        }
        cx.notify();
    }

    /// Asks for the password of `archive` as the active pane's extraction would.
    #[cfg(test)]
    pub(crate) fn ask_password_for_test(
        &mut self,
        archive: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.active_view().clone();
        let ask = PasswordAsk {
            archive,
            here: false,
            wrong: false,
        };
        self.ask_password(&view, &ask, window, cx);
    }

    #[cfg(test)]
    pub(crate) fn archive_password_for_test(&self) -> Option<Entity<ArchivePasswordDialog>> {
        self.dialogs
            .archive_password
            .as_ref()
            .map(|slot| slot.dialog.clone())
    }

    fn on_net_dialog(
        &mut self,
        _: &Entity<NetDialog>,
        event: &NetDialogEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.dialogs.net.take() else {
            return;
        };
        self.focus_active(window, cx);
        match event {
            NetDialogEvent::Closed => {
                Leaving::start(
                    self,
                    slot.dialog.clone(),
                    |this| &mut this.dialogs.net_closing,
                    cx,
                );
            }
            NetDialogEvent::UseSystemDialog => self.system_drive_dialog(true, window, cx),
            NetDialogEvent::Connected => {
                // Reload the sidebar drives and reopen the path in the tab that asked to log in.
                self.reload_all_places(cx);
                if let Some((view, path)) = slot.after {
                    view.update(cx, |v, cx| {
                        v.navigate(path, arke_core::NavKind::New, cx);
                    });
                }
            }
            NetDialogEvent::RemoteConnected { place, save } => {
                let url = place.url.clone();
                if *save {
                    let place = place.clone();
                    SettingsStore::global(cx).update(cx, |s, cx| {
                        s.update(|st| st.save_remote_place(place), cx);
                    });
                } else {
                    // Signed in again: keep the saved location's key file up to date.
                    SettingsStore::global(cx).update(cx, |s, cx| {
                        s.update(
                            |st| {
                                if let Some(saved) =
                                    st.remote_places.iter_mut().find(|p| p.url == place.url)
                                {
                                    saved.key_file.clone_from(&place.key_file);
                                }
                            },
                            cx,
                        );
                    });
                }
                // Reopen where sign-in was asked for (that folder, not just the server), or open
                // the new location in the active tab.
                let (view, path) = match slot.after {
                    Some((view, path)) => (view, reopen_path_after_sign_in(path, &place.url)),
                    None => (self.active_view().clone(), url),
                };
                view.update(cx, |v, cx| v.navigate(path, arke_core::NavKind::New, cx));
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn net_dialog_for_test(&self) -> Option<Entity<NetDialog>> {
        self.dialogs.net.as_ref().map(|slot| slot.dialog.clone())
    }
}
