//! GPUI tests for the colour tags of folders (`labels.rs`).

use super::*;
use crate::labels;
use crate::settings::{Settings, SettingsStore};

fn settings(cx: &mut VisualTestContext) -> Settings {
    cx.update(|_, cx| SettingsStore::global(cx).read(cx).settings.clone())
}

fn tagged(settings: &Settings, path: &str) -> Option<u32> {
    settings.label_of(Path::new(path)).map(|label| label.id)
}

/// The folders inside a tagged one follow it, unless they have another tag or were told to have
/// none; a deleted tag is as good as none given.
#[test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn folders_inside_follow_the_tag() {
    let mut s = Settings::default();
    let set = |s: &mut Settings, path: &str, id| s.set_label(Path::new(path), id);
    assert_eq!(tagged(&s, r"\\nas\p\A\CAD"), None);
    set(&mut s, r"\\nas\p\A", Some(1));
    assert_eq!(tagged(&s, r"\\nas\p\A\CAD\x"), Some(1));
    assert_eq!(tagged(&s, r"\\NAS\p\a\cad"), Some(1), "whatever the case");
    assert_eq!(tagged(&s, r"\\nas\p\AB"), None);
    set(&mut s, r"\\nas\p\A\CAD", Some(2));
    assert_eq!(tagged(&s, r"\\nas\p\A\CAD\x"), Some(2));
    assert_eq!(tagged(&s, r"\\nas\p\A"), Some(1));
    // Its tag taken off, it doesn't fall back to the one above.
    set(&mut s, r"\\nas\p\A\CAD", None);
    assert_eq!(tagged(&s, r"\\nas\p\A\CAD\x"), None);
    set(&mut s, r"\\nas\p\A", None);
    assert_eq!(tagged(&s, r"\\nas\p\A"), None);
    assert!(
        !s.labeled_folders.contains_key(r"\\nas\p\a"),
        "nothing left"
    );
    // Deleting a tag takes it off its folders.
    set(&mut s, r"D:\b", Some(3));
    let left = s.folder_labels.iter().filter(|l| l.id != 3).cloned();
    s.set_labels(left.collect());
    assert_eq!(tagged(&s, r"D:\b"), None);
    // The tags are in the settings file, and read back.
    set(&mut s, r"D:\b", Some(4));
    let text = serde_json::to_vec(&s).unwrap();
    let read: Settings = serde_json::from_slice(&text).unwrap();
    assert_eq!(tagged(&read, r"D:\b\c"), Some(4));
    assert_eq!(read.folder_labels, s.folder_labels);
}

/// Tabs on folders of the same name are told apart by the nearest folder above that differs.
#[test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn same_names_say_the_folder_above() {
    let tell = |paths: &[&str]| {
        let folders: Vec<Option<PathBuf>> = paths.iter().map(|p| Some(p.into())).collect();
        let titles: Vec<gpui::SharedString> = folders
            .iter()
            .map(|p| {
                let name = p.as_ref().unwrap().file_name().unwrap();
                name.to_string_lossy().into_owned().into()
            })
            .collect();
        labels::tell_apart(&titles, &folders)
    };
    let some = |name: &str| Some(name.to_owned());
    assert_eq!(
        tell(&[r"D:\KT\CAD", r"D:\KC\CAD", r"D:\KC\PDF"]),
        [some("KT"), some("KC"), None]
    );
    assert_eq!(
        tell(&[r"D:\1\DWG\CAD", r"D:\2\DWG\CAD"]),
        [some("1"), some("2")]
    );
    assert_eq!(tell(&[r"D:\KT\CAD", r"D:\kt\cad"]), [None, None]);
}

/// Picked in a tab's menu, a tag shows on the tab, beside the path and, for a folder in it, not in
/// the list (it only follows); given to that folder itself it does. A rename takes it along.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn a_tag_shows_wherever_the_folder_does(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\kt", vec![dir("CAD")]);
    fs.insert_dir(r"C:\kt\CAD", vec![]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\kt");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\kt"));
    assert!(cx.debug_bounds("path-label").is_none());

    let row = settings(cx).folder_labels[1].shown();
    super::side_menus::open_tab_menu(cx, 0);
    super::side_menus::pick(cx, &t!("menu.label"));
    super::side_menus::pick(cx, &row);
    assert_eq!(tagged(&settings(cx), r"C:\kt"), Some(2));
    assert!(cx.debug_bounds("path-label").is_some(), "beside the path");
    assert!(cx.debug_bounds("tab-label-0").is_some(), "on the tab");
    let dot: &'static str = Box::leak(format!("label-dot:{row}").into_boxed_str());
    assert!(cx.debug_bounds(dot).is_none(), "it only follows");

    cx.update(|_, cx| labels::give(&[PathBuf::from(r"C:\kt\CAD")], Some(2), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds(dot).is_some(), "in the list");

    let pair = (PathBuf::from(r"C:\kt"), PathBuf::from(r"C:\Kien truc"));
    cx.update(|_, cx| crate::workspace::follow_own_renames(&[pair], cx));
    let now = settings(cx);
    assert_eq!(tagged(&now, r"C:\Kien truc\other"), Some(2));
    assert_eq!(tagged(&now, r"C:\Kien truc\CAD"), Some(2));
    assert_eq!(tagged(&now, r"C:\kt"), None);
}

/// "Manage tags…": a tag is added, renamed and recoloured, and nothing changes until it is saved.
#[gpui::test]
fn tags_are_managed_in_a_dialog(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\o");
    let open = |cx: &mut VisualTestContext| {
        ws.update_in(cx, Workspace::open_labels);
        cx.run_until_parked();
    };
    let click = |cx: &mut VisualTestContext, name: &'static str| {
        let at = cx.debug_bounds(name).expect(name).center();
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    };
    let before = settings(cx).folder_labels;
    open(cx);
    // The first tag's name has the keyboard.
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Nha A");
    click(cx, "label-color-0-4");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(settings(cx).folder_labels, before, "not saved");
    open(cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Nha A");
    click(cx, "label-color-0-4");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let after = settings(cx).folder_labels;
    assert_eq!(after[0].name, "Nha A");
    assert_eq!(after[0].color, labels::PALETTE[4]);
    assert_eq!(
        after[1..],
        before[1..],
        "the others keep their built-in names"
    );
}

/// In the file list, the menu of folders tags every selected one, the menu of the empty space the
/// folder shown, and a file has no such row.
#[gpui::test]
#[cfg_attr(not(windows), ignore = "written with Windows paths")]
fn the_list_menu_tags_folders(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![dir("a"), dir("b"), file("c.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\p");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    let row = format!("{} ›", t!("menu.label"));
    right_click(&view, cx, Some(2));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(!labels.contains(&row), "not for a file: {labels:?}");

    view.update(cx, |v, _| {
        v.selection.select_names(["a", "b"].map(Arc::<str>::from));
    });
    right_click(&view, cx, Some(0));
    let labels = menu_labels(&view, cx).expect("menu should be open");
    assert!(labels.contains(&row), "{labels:?}");
    run_command(&view, cx, MenuCommand::SetLabel(Some(3)));
    let now = settings(cx);
    assert_eq!(tagged(&now, r"C:\p\a"), Some(3));
    assert_eq!(tagged(&now, r"C:\p\b"), Some(3));
    assert_eq!(tagged(&now, r"C:\p"), None);

    right_click(&view, cx, None);
    run_command(&view, cx, MenuCommand::SetLabel(Some(1)));
    let now = settings(cx);
    assert_eq!(tagged(&now, r"C:\p"), Some(1));
    assert_eq!(tagged(&now, r"C:\p\a"), Some(3), "its own stays");
}
