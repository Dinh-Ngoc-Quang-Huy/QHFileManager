//! QHFileManager: "Clean up junk files". A search of a folder and its subfolders for the files
//! whose extension is one of the junk ones in the settings (`junk_exts`, AutoCAD's `.bak`,
//! `.dwl`... until changed): the results are the list to check, and Delete sends what is
//! selected there to the Recycle Bin as anywhere else.

use std::path::PathBuf;

use gpui::{App, Context, Window};

use super::Explorer;
use crate::settings::SettingsStore;

/// The search for `exts` (`;`, `,` or spaces between them, a leading `.` or `*.` allowed): files
/// only, any of the extensions. None without one.
pub(crate) fn junk_query(exts: &str) -> Option<String> {
    let list = junk_list(exts);
    (!list.is_empty()).then(|| format!("file: ext:{}", list.join(";")))
}

/// The extensions in the setting, as written there (no `.` or `*.`).
pub(crate) fn junk_list(exts: &str) -> Vec<&str> {
    exts.split([';', ',', ' '])
        .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.'))
        .filter(|e| !e.is_empty())
        .collect()
}

/// The extensions of the files in `targets`, lowercase, each once; folders and files without one
/// add none.
pub(crate) fn file_exts(targets: &[(PathBuf, bool)]) -> Vec<String> {
    let mut exts: Vec<String> = Vec::new();
    for (path, is_dir) in targets {
        if *is_dir {
            continue;
        }
        if let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase())
            && !ext.is_empty()
            && !exts.contains(&ext)
        {
            exts.push(ext);
        }
    }
    exts
}

/// Whether every one of `exts` is a junk extension already.
pub(crate) fn all_junk(setting: &str, exts: &[String]) -> bool {
    let list = junk_list(setting);
    exts.iter()
        .all(|e| list.iter().any(|j| j.eq_ignore_ascii_case(e)))
}

/// The setting with `exts` taken out when all of them are in it, else with the missing ones
/// added at the end.
pub(crate) fn toggle_junk(setting: &str, exts: &[String]) -> String {
    let list = junk_list(setting);
    let kept: Vec<&str> = if all_junk(setting, exts) {
        list.into_iter()
            .filter(|j| !exts.iter().any(|e| j.eq_ignore_ascii_case(e)))
            .collect()
    } else {
        let mut list = list;
        for e in exts {
            if !list.iter().any(|j| j.eq_ignore_ascii_case(e)) {
                list.push(e);
            }
        }
        list
    };
    kept.join(";")
}

/// The setting with the extensions in `typed` (written as in the setting) added at the end, those
/// it has already left out.
pub(crate) fn add_junk(setting: &str, typed: &str) -> String {
    let exts: Vec<String> = junk_list(typed)
        .into_iter()
        .map(str::to_lowercase)
        .collect();
    let mut list = junk_list(setting);
    for e in &exts {
        if !list.iter().any(|j| j.eq_ignore_ascii_case(e)) {
            list.push(e);
        }
    }
    list.join(";")
}

/// The setting without `ext`.
pub(crate) fn remove_junk(setting: &str, ext: &str) -> String {
    junk_list(setting)
        .into_iter()
        .filter(|j| !j.eq_ignore_ascii_case(ext))
        .collect::<Vec<_>>()
        .join(";")
}

/// "“.bak”", "“.bak”, “.tmp”": the extensions as the menu names them.
pub(crate) fn ext_names(exts: &[String]) -> String {
    exts.iter()
        .map(|e| format!("“.{e}”"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Explorer {
    /// Lists the junk files in `dir` and its subfolders, as a search, the list focused so
    /// Ctrl+A and Delete clear them.
    pub(crate) fn clean_junk(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let exts = SettingsStore::global(cx)
            .read(cx)
            .settings
            .junk_exts
            .clone();
        let Some(query) = junk_query(&exts) else {
            return;
        };
        self.search_in_folder(dir, window, cx);
        self.write_query(query, None, false, window, cx);
        window.focus(&self.list_focus, cx);
    }
}

/// Adds the extensions of the files in `targets` to the junk ones, or takes them out when they
/// all are already.
pub(crate) fn toggle_junk_exts(targets: &[(PathBuf, bool)], cx: &mut App) {
    let exts = file_exts(targets);
    if exts.is_empty() {
        return;
    }
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(|s| s.junk_exts = toggle_junk(&s.junk_exts, &exts), cx);
    });
}

#[cfg(test)]
mod tests {
    use arke_core::index_query::{Clock, Kind, Query};

    #[test]
    fn the_junk_extensions_make_a_files_only_search() {
        let query = super::junk_query(" .bak; *.DWL, dwl2 sv$ ;;").unwrap();
        assert_eq!(query, "file: ext:bak;DWL;dwl2;sv$");
        let parsed = Query::parse(&query, Clock::default());
        assert_eq!(parsed.ext, ["bak", "dwl", "dwl2", "sv$"]);
        assert_eq!(parsed.kind, Some(Kind::File));
        assert!(parsed.text.is_empty());
        assert_eq!(super::junk_query(" ; "), None);
        assert!(super::junk_query(crate::settings::DEFAULT_JUNK_EXTS).is_some());
    }

    #[test]
    fn a_file_menu_adds_or_takes_out_its_extension() {
        use std::path::PathBuf;
        let targets = [
            (PathBuf::from(r"C:\a\x.BAK"), false),
            (PathBuf::from(r"C:\a\y.bak"), false),
            (PathBuf::from(r"C:\a\z.log"), false),
            (PathBuf::from(r"C:\a\noext"), false),
            (PathBuf::from(r"C:\a\dir.d"), true),
        ];
        let exts = super::file_exts(&targets);
        assert_eq!(exts, ["bak", "log"]);
        assert_eq!(super::ext_names(&exts), "“.bak”, “.log”");
        // Not all in: the missing one is added.
        assert!(!super::all_junk("bak;tmp", &exts));
        assert_eq!(super::toggle_junk("bak;tmp", &exts), "bak;tmp;log");
        // All in: both come out, whatever their case.
        assert!(super::all_junk(".BAK; tmp; log", &exts));
        assert_eq!(super::toggle_junk(".BAK; tmp; log", &exts), "tmp");
    }

    #[test]
    fn the_settings_chips_add_and_remove_one_at_a_time() {
        assert_eq!(
            super::add_junk("bak;tmp", " .LOG, *.tmp ;old"),
            "bak;tmp;log;old"
        );
        assert_eq!(super::add_junk("", "bak"), "bak");
        assert_eq!(super::remove_junk("bak;TMP;log", "tmp"), "bak;log");
        assert_eq!(super::remove_junk("bak", "bak"), "");
    }
}
