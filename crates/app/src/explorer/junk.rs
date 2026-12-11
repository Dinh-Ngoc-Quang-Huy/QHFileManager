//! QHFileManager: "Clean up junk files". A search of a folder and its subfolders for the files
//! whose extension is one of the junk ones in the settings (`junk_exts`, AutoCAD's `.bak`,
//! `.dwl`... until changed): the results are the list to check, and Delete sends what is
//! selected there to the Recycle Bin as anywhere else.

use std::path::PathBuf;

use gpui::{Context, Window};

use super::Explorer;
use crate::settings::SettingsStore;

/// The search for `exts` (`;`, `,` or spaces between them, a leading `.` or `*.` allowed): files
/// only, any of the extensions. None without one.
pub(crate) fn junk_query(exts: &str) -> Option<String> {
    let list: Vec<&str> = exts
        .split([';', ',', ' '])
        .map(|e| e.trim().trim_start_matches('*').trim_start_matches('.'))
        .filter(|e| !e.is_empty())
        .collect();
    (!list.is_empty()).then(|| format!("file: ext:{}", list.join(";")))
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
}
