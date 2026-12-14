//! QHFileManager: batch rename the way PowerToys PowerRename does it. Search for text (or a
//! regular expression) and replace it, in the name, the extension or both, first match or every
//! one, case told apart or not; then lower case, UPPER CASE, Title case or Each Word; with
//! "Enumerate items" a `${}` in the replacement counts (`${start=10,increment=5,padding=3}`), and
//! `$YYYY`, `$MM`, `$DD`, `$hh`, `$mm`, `$ss` (the file's creation time) and `${rstringalnum=6}`
//! are filled in. Every item and its new name are shown first; the renames then run as one
//! operation with one undo ([`arke_platform::FileOp::RenameMany`]).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// What part of the name the search and replace works on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The name without its extension.
    #[default]
    Name,
    /// The extension only (`edb` of `model.edb`).
    Ext,
    /// The whole name.
    Both,
}

/// Text formatting, applied after the replacing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// Words capitalized except short ones (a, of, the…) after the first.
    Title,
    /// Every word capitalized.
    EachWord,
}

/// What the dialog says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "PowerRename's own check boxes, each on its own"
)]
pub(crate) struct Rules {
    pub(crate) search: String,
    pub(crate) replace: String,
    pub(crate) regex: bool,
    /// Every match, not only the first.
    pub(crate) match_all: bool,
    pub(crate) match_case: bool,
    /// `${…}` in the replacement counts items.
    pub(crate) enumerate: bool,
    pub(crate) scope: Scope,
    pub(crate) case: Case,
    /// Leave files out.
    pub(crate) no_files: bool,
    /// Leave folders out.
    pub(crate) no_folders: bool,
    /// Rename what is inside the selected folders too.
    pub(crate) subfolders: bool,
}

/// One item that may be renamed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    /// 0 for a selected item, 1 for what is in a selected folder, and so on.
    pub(crate) depth: usize,
    /// Creation time, local: year, month, day, hour, minute, second.
    pub(crate) created: Option<[u16; 6]>,
}

/// Why an item can't take its new name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Empty,
    /// `\ / : * ? " < > |`, or a name ending in a dot or a space.
    Invalid,
    /// Another item of the list gets the same name.
    Duplicate,
    /// Something else in the folder has that name.
    Taken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) depth: usize,
    pub(crate) old: String,
    pub(crate) new: String,
    /// Left out by the rules (files, folders, subfolders) or unticked.
    pub(crate) skipped: bool,
    pub(crate) problem: Option<Problem>,
}

impl Row {
    /// It gets a new name.
    pub(crate) fn changes(&self) -> bool {
        !self.skipped && self.problem.is_none() && self.new != self.old
    }
}

/// `(name, extension)` with the dot in neither; a leading dot as in `.gitignore` is no extension.
fn split(name: &str, is_dir: bool) -> (&str, Option<&str>) {
    if is_dir {
        return (name, None);
    }
    match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], Some(&name[at + 1..])),
        _ => (name, None),
    }
}

/// A random generator good enough for `${rstring…}`, seeded once per plan.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn pick(&mut self, from: &[u8], n: usize) -> String {
        (0..n)
            .map(|_| {
                let i = usize::try_from(self.next() % from.len() as u64).unwrap_or(0);
                char::from(from[i])
            })
            .collect()
    }
}

const ALPHA: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &[u8] = b"0123456789";
const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The `${…}` options: `start`, `increment`, `padding`; anything else is ignored.
fn counter_spec(body: &str) -> (i64, i64, usize) {
    let (mut start, mut step, mut pad) = (0, 1, 0);
    for part in body.split(',') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "start" => start = value.parse().unwrap_or(0),
            "increment" => step = value.parse().unwrap_or(1),
            "padding" => pad = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    (start, step, pad)
}

/// Date and time variables, the longest name first (`$YYYY` before `$YY`): the part of the
/// creation time and its width (0: no zero padding).
const DATE_TOKENS: [(&str, usize, usize); 13] = [
    ("$YYYY", 0, 4),
    ("$YY", 0, 2),
    ("$Y", 0, 1),
    ("$MM", 1, 2),
    ("$M", 1, 0),
    ("$DD", 2, 2),
    ("$D", 2, 0),
    ("$hh", 3, 2),
    ("$h", 3, 0),
    ("$mm", 4, 2),
    ("$m", 4, 0),
    ("$ss", 5, 2),
    ("$s", 5, 0),
];

/// `replace` with the variables filled in for the `n`th renamed item (from 0).
fn expand(
    replace: &str,
    enumerate: bool,
    n: i64,
    created: Option<[u16; 6]>,
    rng: &mut Rng,
) -> String {
    let mut out = String::with_capacity(replace.len());
    let mut rest = replace;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        // ${…}: a counter or a random string.
        if let Some((inner, after)) = tail.strip_prefix("${").and_then(|t| t.split_once('}')) {
            let random = inner
                .split_once('=')
                .and_then(|(k, v)| Some((k.trim(), v.trim().parse::<usize>().ok()?)));
            match random {
                Some(("rstringalnum", len)) => out.push_str(&rng.pick(ALNUM, len.min(64))),
                Some(("rstringalpha", len)) => out.push_str(&rng.pick(ALPHA, len.min(64))),
                Some(("rstringdigit", len)) => out.push_str(&rng.pick(DIGITS, len.min(64))),
                _ if enumerate => {
                    let (start, step, pad) = counter_spec(inner);
                    let value = start + n * step;
                    if value < 0 {
                        out.push('-');
                    }
                    let _ = write!(out, "{:0pad$}", value.unsigned_abs(), pad = pad.min(20));
                }
                _ => out.push_str(&tail[..inner.len() + 3]),
            }
            rest = after;
            continue;
        }
        let token = DATE_TOKENS.iter().find(|(t, _, _)| tail.starts_with(t));
        if let (Some((name, part, width)), Some(parts)) = (token, created) {
            {
                let value = u32::from(parts[*part]);
                let text = match (*part, *width) {
                    (0, 2) => format!("{:02}", value % 100),
                    (0, 1) => format!("{}", value % 10),
                    (_, 0) | (0, _) => value.to_string(),
                    _ => format!("{value:02}"),
                };
                out.push_str(&text);
                rest = &tail[name.len()..];
            }
        } else {
            out.push('$');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// `text` with the plain-text search replaced (first match or all).
fn replace_text(text: &str, find: &str, with: &str, all: bool, match_case: bool) -> String {
    if find.is_empty() {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let needle: Vec<char> = find.chars().collect();
    let same = |a: char, b: char| a == b || (!match_case && a.to_lowercase().eq(b.to_lowercase()));
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut done = false;
    while i < chars.len() {
        if !done
            && i + needle.len() <= chars.len()
            && chars[i..i + needle.len()]
                .iter()
                .zip(&needle)
                .all(|(a, b)| same(*a, *b))
        {
            out.push_str(with);
            i += needle.len();
            done = !all;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

const SMALL_WORDS: [&str; 15] = [
    "a", "an", "the", "and", "but", "or", "for", "nor", "of", "on", "in", "at", "to", "by", "as",
];

fn words_case(text: &str, title: bool) -> String {
    fn flush(word: &mut String, out: &mut String, first_word: &mut bool, title: bool) {
        if word.is_empty() {
            return;
        }
        let lower = word.to_lowercase();
        if title && !*first_word && SMALL_WORDS.contains(&lower.as_str()) {
            out.push_str(&lower);
        } else {
            let mut chars = lower.chars();
            if let Some(c) = chars.next() {
                out.extend(c.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
        *first_word = false;
        word.clear();
    }
    let mut out = String::with_capacity(text.len());
    let mut first_word = true;
    let mut word = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out, &mut first_word, title);
            out.push(c);
        }
    }
    flush(&mut word, &mut out, &mut first_word, title);
    out
}

fn format_case(text: &str, case: Case) -> String {
    match case {
        Case::Keep => text.to_owned(),
        Case::Lower => text.to_lowercase(),
        Case::Upper => text.to_uppercase(),
        Case::Title => words_case(text, true),
        Case::EachWord => words_case(text, false),
    }
}

fn invalid(name: &str) -> bool {
    name.chars()
        .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ')
        || name.ends_with(['.', ' '])
}

fn folder(path: &Path) -> PathBuf {
    path.parent().map_or_else(PathBuf::new, Path::to_path_buf)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_default(|n| n.to_string_lossy().into_owned())
}

/// The compiled search.
enum Search {
    None,
    Text,
    Regex(regex::Regex),
}

fn search(rules: &Rules) -> Result<Search, String> {
    if rules.search.is_empty() {
        return Ok(Search::None);
    }
    if !rules.regex {
        return Ok(Search::Text);
    }
    regex::RegexBuilder::new(&rules.search)
        .case_insensitive(!rules.match_case)
        .size_limit(1 << 20)
        .build()
        .map(Search::Regex)
        .map_err(|e| e.to_string())
}

/// The part's new text, and whether the search found something in it.
fn replace_part(part: &str, search: &Search, with: &str, rules: &Rules) -> (String, bool) {
    match search {
        Search::None => (part.to_owned(), false),
        Search::Text => {
            let (p, s) = if rules.match_case {
                (part.to_owned(), rules.search.clone())
            } else {
                (part.to_lowercase(), rules.search.to_lowercase())
            };
            let hit = p.contains(&s);
            let new = replace_text(part, &rules.search, with, rules.match_all, rules.match_case);
            (new, hit)
        }
        Search::Regex(re) => {
            let new = if rules.match_all {
                re.replace_all(part, with)
            } else {
                re.replace(part, with)
            };
            (new.into_owned(), re.is_match(part))
        }
    }
}

/// The new name of one item: `renamed` items before it were found by the search.
fn new_name(
    item: &Item,
    old: &str,
    search: &Search,
    rules: &Rules,
    renamed: &mut i64,
    rng: &mut Rng,
) -> String {
    let (stem, ext) = split(old, item.is_dir);
    let part = match rules.scope {
        Scope::Name => stem,
        Scope::Ext => ext.unwrap_or_default(),
        Scope::Both => old,
    };
    let with = expand(&rules.replace, rules.enumerate, *renamed, item.created, rng);
    let (replaced, matched) = replace_part(part, search, &with, rules);
    if matched {
        *renamed += 1;
    }
    let part = format_case(&replaced, rules.case);
    match (rules.scope, ext) {
        (Scope::Name, Some(ext)) => format!("{part}.{ext}"),
        (Scope::Name, None) | (Scope::Both, _) => part,
        (Scope::Ext, _) if item.is_dir => old.to_owned(),
        (Scope::Ext, _) if part.is_empty() => stem.to_owned(),
        (Scope::Ext, _) => format!("{stem}.{part}"),
    }
}

/// The list as the rules rename it, `unticked` left as they are. `Err` is a regular expression
/// that doesn't compile, with why.
pub(crate) fn plan(
    items: &[Item],
    rules: &Rules,
    unticked: &HashSet<PathBuf>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<Vec<Row>, String> {
    let search = search(rules)?;
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x9e37_79b9, |d| d.subsec_nanos().into());
    let mut rng = Rng(seed | 1);
    let mut renamed: i64 = 0;
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let old = name_of(&item.path);
        let skipped = (item.is_dir && rules.no_folders)
            || (!item.is_dir && rules.no_files)
            || (item.depth > 0 && !rules.subfolders)
            || unticked.contains(&item.path);
        let new = if skipped {
            old.clone()
        } else {
            new_name(item, &old, &search, rules, &mut renamed, &mut rng)
        };
        let bare = rules.scope == Scope::Name
            && split(&old, item.is_dir).1.is_some_and(|ext| {
                new.strip_suffix(ext)
                    .and_then(|s| s.strip_suffix('.'))
                    .is_some_and(|s| s.trim().is_empty())
            });
        let problem = if skipped {
            None
        } else if new.trim().is_empty() || bare {
            Some(Problem::Empty)
        } else if invalid(&new) {
            Some(Problem::Invalid)
        } else {
            None
        };
        rows.push(Row {
            path: item.path.clone(),
            is_dir: item.is_dir,
            depth: item.depth,
            old,
            new,
            skipped,
            problem,
        });
    }
    mark_clashes(&mut rows, exists);
    Ok(rows)
}

/// Two items given one name, or a name taken by something that isn't renamed away.
fn mark_clashes(rows: &mut [Row], exists: &dyn Fn(&Path) -> bool) {
    let mut seen: HashMap<(PathBuf, String), usize> = HashMap::new();
    for ix in 0..rows.len() {
        if rows[ix].skipped {
            continue;
        }
        let key = (folder(&rows[ix].path), rows[ix].new.to_lowercase());
        if let Some(&first) = seen.get(&key) {
            for i in [first, ix] {
                rows[i].problem.get_or_insert(Problem::Duplicate);
            }
        } else {
            seen.insert(key, ix);
        }
    }
    let leaving: HashSet<(PathBuf, String)> = rows
        .iter()
        .filter(|r| r.changes())
        .map(|r| (folder(&r.path), r.old.to_lowercase()))
        .collect();
    for row in rows.iter_mut() {
        if !row.changes() || row.new.eq_ignore_ascii_case(&row.old) {
            continue;
        }
        let dir = folder(&row.path);
        if !leaving.contains(&(dir.clone(), row.new.to_lowercase())) && exists(&dir.join(&row.new))
        {
            row.problem = Some(Problem::Taken);
        }
    }
}

/// The renames to run: deepest items first (so a folder is renamed after what is in it), and in
/// each folder in an order where no item takes a name another one still has; items renamed round
/// in a circle go by a temporary name. `None` when a row has a problem.
pub(crate) fn renames(rows: &[Row]) -> Option<Vec<(PathBuf, String)>> {
    if rows.iter().any(|r| !r.skipped && r.problem.is_some()) {
        return None;
    }
    let deepest = rows.iter().map(|r| r.depth).max().unwrap_or(0);
    let mut out = Vec::new();
    for depth in (0..=deepest).rev() {
        let mut pending: Vec<(PathBuf, String)> = rows
            .iter()
            .filter(|r| r.depth == depth && r.changes())
            .map(|r| (r.path.clone(), r.new.clone()))
            .collect();
        let mut parked = Vec::new();
        while !pending.is_empty() {
            let held: HashSet<(PathBuf, String)> = pending
                .iter()
                .map(|(p, _)| (folder(p), name_of(p).to_lowercase()))
                .collect();
            let free = pending.iter().position(|(path, new)| {
                name_of(path).eq_ignore_ascii_case(new)
                    || !held.contains(&(folder(path), new.to_lowercase()))
            });
            if let Some(ix) = free {
                out.push(pending.remove(ix));
            } else {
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
    }
    Some(out)
}

/// The selected items, then everything inside the selected folders (links not followed) with its
/// depth, at most `cap` items in all.
pub(crate) fn gather(selected: &[(PathBuf, bool)], cap: usize) -> Vec<(PathBuf, bool, usize)> {
    let mut out: Vec<(PathBuf, bool, usize)> =
        selected.iter().map(|(p, d)| (p.clone(), *d, 0)).collect();
    let mut stack: Vec<(PathBuf, usize)> = selected
        .iter()
        .filter(|(_, d)| *d)
        .map(|(p, _)| (p.clone(), 1))
        .collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<(PathBuf, bool)> = read
            .filter_map(Result::ok)
            .filter_map(|e| {
                let kind = e.file_type().ok()?;
                (!kind.is_symlink()).then(|| (e.path(), kind.is_dir()))
            })
            .collect();
        children.sort_by_key(|(p, _)| name_of(p).to_lowercase());
        for (path, is_dir) in children {
            if out.len() >= cap {
                return out;
            }
            if is_dir {
                stack.push((path.clone(), depth + 1));
            }
            out.push((path, is_dir, depth));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<Item> {
        names
            .iter()
            .map(|n| Item {
                path: PathBuf::from(format!(r"C:\d\{n}")),
                is_dir: !n.contains('.'),
                depth: 0,
                created: Some([2026, 3, 7, 9, 5, 2]),
            })
            .collect()
    }

    fn run(names: &[&str], rules: &Rules) -> Vec<String> {
        plan(&items(names), rules, &HashSet::new(), &|_: &Path| false)
            .unwrap()
            .into_iter()
            .map(|r| r.new)
            .collect()
    }

    fn rules(search: &str, replace: &str) -> Rules {
        Rules {
            search: search.into(),
            replace: replace.into(),
            ..Rules::default()
        }
    }

    #[test]
    fn plain_text_first_or_every_match_in_the_chosen_part() {
        let r = rules("a", "x");
        assert_eq!(run(&["banana.aaa"], &r), ["bxnana.aaa"]);
        let all = Rules {
            match_all: true,
            ..r
        };
        assert_eq!(run(&["banana.aaa"], &all), ["bxnxnx.aaa"]);
        let ext = Rules {
            scope: Scope::Ext,
            ..all.clone()
        };
        assert_eq!(run(&["banana.aaa"], &ext), ["banana.xxx"]);
        let both = Rules {
            scope: Scope::Both,
            ..all
        };
        assert_eq!(run(&["banana.aaa"], &both), ["bxnxnx.xxx"]);
        let cased = Rules {
            match_case: true,
            ..rules("A", "x")
        };
        assert_eq!(run(&["banana.txt"], &cased), ["banana.txt"]);
    }

    #[test]
    fn regular_expressions_with_groups() {
        let r = Rules {
            regex: true,
            ..rules(r"^(\w+)_(\d+)$", "$2-$1")
        };
        assert_eq!(run(&["plan_12.dwg"], &r), ["12-plan.dwg"]);
        let bad = Rules {
            regex: true,
            ..rules("(", "")
        };
        assert!(plan(&items(&["a.txt"]), &bad, &HashSet::new(), &|_: &Path| false).is_err());
    }

    #[test]
    fn enumerate_counts_the_renamed_items() {
        let r = Rules {
            regex: true,
            enumerate: true,
            ..rules(".*", "Ban ve ${start=1,padding=2}")
        };
        assert_eq!(
            run(&["x.pdf", "y.pdf", "z.pdf"], &r),
            ["Ban ve 01.pdf", "Ban ve 02.pdf", "Ban ve 03.pdf"]
        );
        let step = Rules {
            regex: true,
            enumerate: true,
            ..rules("^", "${start=10,increment=5}_")
        };
        assert_eq!(run(&["a.txt", "b.txt"], &step), ["10_a.txt", "15_b.txt"]);
        // Off: ${} stays as typed.
        assert_eq!(run(&["a.txt"], &rules("a", "${}")), ["${}.txt"]);
    }

    #[test]
    fn dates_and_random_strings() {
        assert_eq!(
            run(&["a.txt"], &rules("a", "$YYYY-$MM-$DD_$hh$mm$ss")),
            ["2026-03-07_090502.txt"]
        );
        assert_eq!(run(&["a.txt"], &rules("a", "$YY$M$D")), ["2637.txt"]);
        let new = &run(&["a.txt"], &rules("a", "${rstringdigit=4}"))[0];
        assert_eq!(new.len(), "0000.txt".len());
        assert!(new[..4].chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn text_formatting() {
        let r = Rules {
            case: Case::Title,
            ..Rules::default()
        };
        assert_eq!(
            run(&["the lord OF the rings.txt"], &r),
            ["The Lord of the Rings.txt"]
        );
        let r = Rules {
            case: Case::EachWord,
            ..Rules::default()
        };
        assert_eq!(run(&["bản vẽ của tôi.dwg"], &r), ["Bản Vẽ Của Tôi.dwg"]);
        let r = Rules {
            case: Case::Upper,
            ..Rules::default()
        };
        assert_eq!(run(&["abc.pdf"], &r), ["ABC.pdf"]);
    }

    #[test]
    fn files_folders_and_ticks_leave_items_out() {
        let list = items(&["a.txt", "afolder"]);
        let r = Rules {
            no_folders: true,
            ..rules("a", "b")
        };
        let rows = plan(&list, &r, &HashSet::new(), &|_: &Path| false).unwrap();
        assert_eq!(rows[0].new, "b.txt");
        assert!(rows[1].skipped);
        let unticked: HashSet<PathBuf> = [list[0].path.clone()].into();
        let rows = plan(&list, &rules("a", "b"), &unticked, &|_: &Path| false).unwrap();
        assert!(rows[0].skipped);
        assert_eq!(rows[1].new, "bfolder");
    }

    #[test]
    fn problems_are_found_before_anything_is_renamed() {
        let list = items(&["a.txt", "b.txt"]);
        let none = |_: &Path| false;
        let rows = plan(&list, &rules("a", "b"), &HashSet::new(), &none).unwrap();
        assert_eq!(rows[0].problem, Some(Problem::Duplicate));
        assert_eq!(renames(&rows), None);
        let rows = plan(&list, &rules("a", "x?"), &HashSet::new(), &none).unwrap();
        assert_eq!(rows[0].problem, Some(Problem::Invalid));
        let rows = plan(&list, &rules("a", ""), &HashSet::new(), &none).unwrap();
        assert_eq!(rows[0].problem, Some(Problem::Empty));
        let taken = |p: &Path| p.ends_with("c.txt");
        let rows = plan(&list, &rules("a", "c"), &HashSet::new(), &taken).unwrap();
        assert_eq!(rows[0].problem, Some(Problem::Taken));
    }

    #[test]
    fn renames_go_deepest_first_and_never_onto_a_name_in_use() {
        let row = |path: &str, depth, new: &str| Row {
            path: PathBuf::from(path),
            is_dir: false,
            depth,
            old: name_of(Path::new(path)),
            new: new.into(),
            skipped: false,
            problem: None,
        };
        let rows = vec![
            row(r"C:\d\1.txt", 0, "2.txt"),
            row(r"C:\d\2.txt", 0, "3.txt"),
            row(r"C:\d\sub\x.txt", 1, "y.txt"),
        ];
        assert_eq!(
            renames(&rows).unwrap(),
            [
                (PathBuf::from(r"C:\d\sub\x.txt"), "y.txt".to_owned()),
                (PathBuf::from(r"C:\d\2.txt"), "3.txt".to_owned()),
                (PathBuf::from(r"C:\d\1.txt"), "2.txt".to_owned()),
            ]
        );
        let swap = vec![
            row(r"C:\d\1.txt", 0, "2.txt"),
            row(r"C:\d\2.txt", 0, "1.txt"),
        ];
        let plan = renames(&swap).unwrap();
        assert_eq!(plan.len(), 3);
        assert!(plan[0].1.starts_with("~qh-rename-"));
        assert_eq!(plan[2].1, "2.txt");
    }

    #[test]
    fn subfolders_are_gathered_under_the_selection() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        std::fs::create_dir_all(top.join("inner")).unwrap();
        std::fs::write(top.join("inner").join("f.txt"), b"x").unwrap();
        let all = gather(&[(top.clone(), true)], 100);
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|(p, _, d)| p.ends_with("f.txt") && *d == 2));
        assert_eq!(gather(&[(top, true)], 2).len(), 2);
    }
}
