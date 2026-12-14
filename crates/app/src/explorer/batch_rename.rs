//! QHFileManager: batch rename (like Total Commander's Multi-Rename and PowerRename). The rules
//! (find and replace, a prefix and a suffix, a number, the letter case) give each selected item
//! a new name, shown beside the old one before anything is renamed; the renames then run as one
//! operation with one undo ([`arke_platform::FileOp::RenameMany`]).
//!
//! An extension is kept as it is: the rules change only the name before it (a folder's whole
//! name).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// How the letters of the new name are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Case {
    /// As the rules leave them.
    #[default]
    Keep,
    Lower,
    Upper,
    /// The first letter of each word upper case, the rest lower case.
    Title,
}

/// What the dialog's fields say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rules {
    /// Text to find in the name (empty: nothing replaced).
    pub(crate) find: String,
    /// What each match becomes.
    pub(crate) replace: String,
    /// Find tells `a` from `A`.
    pub(crate) match_case: bool,
    /// Put before the name.
    pub(crate) prefix: String,
    /// Put after the name, before the number and the extension.
    pub(crate) suffix: String,
    /// A number after the name, counting from `start` in the list's order.
    pub(crate) number: bool,
    pub(crate) start: u32,
    /// The number's least digits (zero padded); 0 is as many as the last number has.
    pub(crate) digits: usize,
    pub(crate) case: Case,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            find: String::new(),
            replace: String::new(),
            match_case: false,
            prefix: String::new(),
            suffix: String::new(),
            number: false,
            start: 1,
            digits: 0,
            case: Case::Keep,
        }
    }
}

/// Why an item can't take its new name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// Nothing left of the name.
    Empty,
    /// A character Windows doesn't allow in a name (`\ / : * ? " < > |`), or a name ending in a
    /// dot or a space.
    Invalid,
    /// Another item of the list gets the same name.
    Duplicate,
    /// Something else in the folder has that name.
    Taken,
}

/// One item of the list: its old name, its new one, and what stops it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) path: PathBuf,
    pub(crate) old: String,
    pub(crate) new: String,
    pub(crate) problem: Option<Problem>,
}

impl Row {
    /// The name changes (and nothing stops it).
    pub(crate) fn changes(&self) -> bool {
        self.problem.is_none() && self.new != self.old
    }
}

/// The name split into what the rules change and the extension they keep (`".edb"`, or empty for
/// a folder or a name without one; a leading dot as in `.gitignore` is no extension).
fn split(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// `text` with every `find` replaced by `with`, telling case apart or not.
fn replace_all(text: &str, find: &str, with: &str, match_case: bool) -> String {
    if find.is_empty() {
        return text.to_owned();
    }
    if match_case {
        return text.replace(find, with);
    }
    // Compared a character at a time in lower case, so the replaced parts keep their place in
    // names with letters whose lower case is longer or shorter.
    let chars: Vec<char> = text.chars().collect();
    let needle: Vec<char> = find.chars().flat_map(char::to_lowercase).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        let mut k = 0;
        while k < needle.len() && j < chars.len() {
            let lower: Vec<char> = chars[j].to_lowercase().collect();
            if needle[k..].starts_with(&lower) {
                k += lower.len();
                j += 1;
            } else {
                break;
            }
        }
        if k == needle.len() && j > i {
            out.push_str(with);
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if start {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

/// The new name of `name`, the `ix`th of `count` items.
pub(crate) fn new_name(name: &str, is_dir: bool, ix: usize, count: usize, rules: &Rules) -> String {
    let (stem, ext) = split(name, is_dir);
    let mut stem = replace_all(stem, &rules.find, &rules.replace, rules.match_case);
    stem = format!("{}{stem}{}", rules.prefix, rules.suffix);
    if rules.number {
        let last = u64::from(rules.start) + count.saturating_sub(1) as u64;
        let width = if rules.digits == 0 {
            last.to_string().len()
        } else {
            rules.digits
        };
        let n = u64::from(rules.start) + ix as u64;
        stem = format!("{stem}{n:0width$}");
    }
    stem = match rules.case {
        Case::Keep => stem,
        Case::Lower => stem.to_lowercase(),
        Case::Upper => stem.to_uppercase(),
        Case::Title => title_case(&stem),
    };
    format!("{stem}{ext}")
}

fn invalid(name: &str) -> bool {
    name.chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ')
        || name.ends_with(['.', ' '])
}

/// The list as the rules rename it: `items` (path, is a folder) in their order, `exists` saying
/// whether a name is taken in an item's folder (case ignored, as on Windows).
pub(crate) fn plan(
    items: &[(PathBuf, bool)],
    rules: &Rules,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Row> {
    let count = items.len();
    let mut rows: Vec<Row> = items
        .iter()
        .enumerate()
        .map(|(ix, (path, is_dir))| {
            let old = path
                .file_name()
                .map_or_default(|n| n.to_string_lossy().into_owned());
            let new = new_name(&old, *is_dir, ix, count, rules);
            // The rules keep the extension: nothing before it is an empty name.
            let ext = split(&old, *is_dir).1;
            let bare =
                !ext.is_empty() && new.strip_suffix(ext).is_some_and(|s| s.trim().is_empty());
            let problem = if new.trim().is_empty() || bare {
                Some(Problem::Empty)
            } else if invalid(&new) {
                Some(Problem::Invalid)
            } else {
                None
            };
            Row {
                path: path.clone(),
                old,
                new,
                problem,
            }
        })
        .collect();
    // The same new name twice in one folder.
    let mut seen: HashMap<(PathBuf, String), usize> = HashMap::new();
    for ix in 0..rows.len() {
        let key = (folder(&rows[ix].path), rows[ix].new.to_lowercase());
        if let Some(&first) = seen.get(&key) {
            for i in [first, ix] {
                rows[i].problem.get_or_insert(Problem::Duplicate);
            }
        } else {
            seen.insert(key, ix);
        }
    }
    // A name taken by something that isn't renamed away.
    let sources: HashSet<(PathBuf, String)> = rows
        .iter()
        .map(|r| (folder(&r.path), r.old.to_lowercase()))
        .collect();
    for row in &mut rows {
        if row.problem.is_some() || row.new.eq_ignore_ascii_case(&row.old) {
            continue;
        }
        let dir = folder(&row.path);
        let key = (dir.clone(), row.new.to_lowercase());
        if !sources.contains(&key) && exists(&dir.join(&row.new)) {
            row.problem = Some(Problem::Taken);
        }
    }
    rows
}

fn folder(path: &Path) -> PathBuf {
    path.parent().map_or_else(PathBuf::new, Path::to_path_buf)
}

/// The renames to run, in an order where no item takes a name another one still has: `a → b`
/// after `b → c`. Items renamed round in a circle (`a → b`, `b → a`) go by a temporary name
/// first. `None` when a row has a problem.
pub(crate) fn renames(rows: &[Row]) -> Option<Vec<(PathBuf, String)>> {
    if rows.iter().any(|r| r.problem.is_some()) {
        return None;
    }
    let mut pending: Vec<(PathBuf, String)> = rows
        .iter()
        .filter(|r| r.new != r.old)
        .map(|r| (r.path.clone(), r.new.clone()))
        .collect();
    let mut out = Vec::with_capacity(pending.len());
    let mut parked = Vec::new();
    while !pending.is_empty() {
        let held: HashSet<(PathBuf, String)> = pending
            .iter()
            .map(|(p, _)| {
                (
                    folder(p),
                    p.file_name()
                        .map_or_default(|n| n.to_string_lossy().to_lowercase()),
                )
            })
            .collect();
        let free = pending.iter().position(|(path, new)| {
            let own = path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(new));
            own || !held.contains(&(folder(path), new.to_lowercase()))
        });
        if let Some(ix) = free {
            out.push(pending.remove(ix));
        } else {
            // A circle: the first one steps aside under a name nothing has.
            let (path, new) = pending.remove(0);
            let temp = format!(
                "~qh-rename-{}-{}",
                std::process::id(),
                out.len() + parked.len()
            );
            out.push((path.clone(), temp.clone()));
            parked.push((folder(&path).join(temp), new));
        }
    }
    out.extend(parked);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Rules {
        Rules::default()
    }

    #[test]
    fn the_extension_is_kept_and_the_name_changes() {
        let mut r = rules();
        r.find = "cottron".into();
        r.replace = "Tower".into();
        assert_eq!(
            new_name("M4C_Cottron.EDB", false, 0, 1, &r),
            "M4C_Tower.EDB"
        );
        r.prefix = "QH_".into();
        r.suffix = "_v2".into();
        assert_eq!(
            new_name("M4C_Cottron.EDB", false, 0, 1, &r),
            "QH_M4C_Tower_v2.EDB"
        );
        // A folder's whole name is its name.
        assert_eq!(new_name("Cottron.old", true, 0, 1, &r), "QH_Tower.old_v2");
        // Case told apart: nothing found.
        r.match_case = true;
        assert_eq!(
            new_name("M4C_Cottron.EDB", false, 0, 1, &r),
            "QH_M4C_Cottron_v2.EDB"
        );
        assert_eq!(new_name(".gitignore", false, 0, 1, &rules()), ".gitignore");
    }

    #[test]
    fn numbers_count_in_order_padded_to_the_last() {
        let mut r = rules();
        r.number = true;
        r.suffix = "_".into();
        assert_eq!(new_name("a.txt", false, 0, 12, &r), "a_01.txt");
        assert_eq!(new_name("b.txt", false, 11, 12, &r), "b_12.txt");
        r.digits = 3;
        r.start = 7;
        assert_eq!(new_name("a.txt", false, 0, 2, &r), "a_007.txt");
    }

    #[test]
    fn letter_case() {
        let mut r = rules();
        r.case = Case::Title;
        assert_eq!(
            new_name("bản vẽ KẾT cấu.dwg", false, 0, 1, &r),
            "Bản Vẽ Kết Cấu.dwg"
        );
        r.case = Case::Upper;
        assert_eq!(new_name("abc.pdf", false, 0, 1, &r), "ABC.pdf");
        r.case = Case::Lower;
        assert_eq!(new_name("ABC.PDF", false, 0, 1, &r), "abc.PDF");
    }

    #[test]
    fn problems_are_found_before_anything_is_renamed() {
        let items = [
            (PathBuf::from(r"C:\d\a.txt"), false),
            (PathBuf::from(r"C:\d\b.txt"), false),
        ];
        let none = |_: &Path| false;
        let mut r = rules();
        r.find = "a".into();
        r.replace = "b".into();
        let rows = plan(&items, &r, &none);
        assert_eq!(rows[0].problem, Some(Problem::Duplicate));
        assert_eq!(rows[1].problem, Some(Problem::Duplicate));
        assert_eq!(renames(&rows), None);

        r.replace = "x?".into();
        assert_eq!(plan(&items, &r, &none)[0].problem, Some(Problem::Invalid));
        r.replace = String::new();
        assert_eq!(plan(&items, &r, &none)[0].problem, Some(Problem::Empty));

        r.replace = "c".into();
        let taken = |p: &Path| p.ends_with("c.txt");
        assert_eq!(plan(&items, &r, &taken)[0].problem, Some(Problem::Taken));
    }

    #[test]
    fn renames_run_in_an_order_that_takes_no_name_still_in_use() {
        let items = [
            (PathBuf::from(r"C:\d\1.txt"), false),
            (PathBuf::from(r"C:\d\2.txt"), false),
        ];
        // 1 → 2 and 2 → 3: 2 goes first.
        let rows = vec![
            Row {
                path: items[0].0.clone(),
                old: "1.txt".into(),
                new: "2.txt".into(),
                problem: None,
            },
            Row {
                path: items[1].0.clone(),
                old: "2.txt".into(),
                new: "3.txt".into(),
                problem: None,
            },
        ];
        assert_eq!(
            renames(&rows).unwrap(),
            [
                (PathBuf::from(r"C:\d\2.txt"), "3.txt".to_owned()),
                (PathBuf::from(r"C:\d\1.txt"), "2.txt".to_owned()),
            ]
        );
        // A swap goes by a temporary name.
        let swap = vec![
            Row {
                new: "2.txt".into(),
                ..rows[0].clone()
            },
            Row {
                new: "1.txt".into(),
                ..rows[1].clone()
            },
        ];
        let plan = renames(&swap).unwrap();
        assert_eq!(plan.len(), 3);
        assert!(plan[0].1.starts_with("~qh-rename-"));
        assert_eq!(plan[1], (PathBuf::from(r"C:\d\2.txt"), "1.txt".to_owned()));
        assert_eq!(plan[2].1, "2.txt");
        // A name only another item of the list has now is no problem.
        let mut r = rules();
        r.prefix = "x".into();
        let names = [
            (PathBuf::from(r"C:\d\a.txt"), false),
            (PathBuf::from(r"C:\d\xa.txt"), false),
        ];
        let rows = super::plan(&names, &r, &|_: &Path| true);
        assert_eq!(rows[0].problem, None);
        assert_eq!(rows[1].problem, Some(Problem::Taken));
    }
}
