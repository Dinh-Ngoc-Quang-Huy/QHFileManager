//! GPUI tests for background pictures out of a folder (`backdrop.rs`), with real files: GPUI
//! reads the pictures itself.

use super::*;
use crate::backdrop::{self, Side};
use crate::settings::{Settings, SettingsStore};

fn change(cx: &mut VisualTestContext, with: impl FnOnce(&mut Settings)) {
    cx.update(|_, cx| {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(with, cx));
    });
    cx.run_until_parked();
}

fn images(cx: &mut VisualTestContext) -> (Option<PathBuf>, Option<PathBuf>) {
    cx.update(|_, cx| {
        let store = SettingsStore::global(cx);
        let s = &store.read(cx).settings;
        (s.background_image.clone(), s.background_image_right.clone())
    })
}

/// Waits for the folder to be read and the picture decoded.
fn until(cx: &mut VisualTestContext, what: &str, done: impl Fn(&mut VisualTestContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(cx) {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
}

/// Choosing a folder gives each pane a picture of it, never the same one; the interval changes both
/// and "Next background" the pane it was asked in. A file that is no picture inside is passed over.
#[gpui::test]
fn a_folder_of_pictures_takes_turns(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let names = ["a.png", "b.png", "c.png", "d.png", "e.png"];
    for name in names {
        image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 120, 200, 255]))
            .save_with_format(dir.path().join(name), image::ImageFormat::Png)
            .unwrap();
    }
    std::fs::write(dir.path().join("broken.png"), b"no picture").unwrap();
    std::fs::write(dir.path().join("notes.txt"), b"text").unwrap();
    let good = |p: &Option<PathBuf>| {
        p.as_deref().is_some_and(|p| {
            p.parent() == Some(dir.path())
                && names.contains(&p.file_name().unwrap().to_str().unwrap())
        })
    };
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.update(|_, cx| backdrop::init(Arc::new(arke_core::fs::RealFs), cx));

    change(cx, |s| {
        s.background_folder = Some(dir.path().to_path_buf());
        s.background_minutes = 10;
    });
    until(cx, "a first picture", |cx| images(cx).1.is_some());
    let first = images(cx);
    assert!(good(&first.0) && good(&first.1), "{first:?}");
    assert_ne!(first.0, first.1, "one for each pane");

    cx.executor().advance_clock(Duration::from_mins(11));
    until(cx, "another after the interval", |cx| {
        let now = images(cx);
        now.0 != first.0 && now.1 != first.1
    });
    let second = images(cx);
    assert!(good(&second.0) && good(&second.1), "{second:?}");
    assert_ne!(second.0, second.1);

    // Only the pictures shown are kept in memory.
    for path in names.map(|name| Some(dir.path().join(name))) {
        if path != second.0 && path != second.1 {
            let source = gpui::ImageSource::from(path.unwrap());
            assert!(!cx.update(|_, cx| source.is_asset_cached(cx)));
        }
    }

    change(cx, |s| s.background_minutes = 0);
    cx.update(|_, cx| backdrop::next(Side::Right, cx));
    until(cx, "the right pane's", |cx| images(cx).1 != second.1);
    let third = images(cx);
    assert_eq!(third.0, second.0, "the left one stays");
    assert!(good(&third.1) && third.1 != third.0, "{third:?}");
}

/// A folder without pictures says so and leaves the background alone.
#[gpui::test]
fn a_folder_without_pictures_changes_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (_ws, cx) = setup_workspace(cx, fs, r"C:\o");
    cx.update(|_, cx| backdrop::init(Arc::new(arke_core::fs::RealFs), cx));
    change(cx, |s| s.background_folder = Some(dir.path().to_path_buf()));
    until(cx, "it says so", |cx| {
        cx.update(|_, cx| backdrop::folder_empty(cx))
    });
    assert_eq!(images(cx), (None, None));
}
