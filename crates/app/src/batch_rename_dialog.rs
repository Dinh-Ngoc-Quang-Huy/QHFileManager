//! QHFileManager: the batch rename dialog (Ctrl+M, or "Batch rename…" on a selection), laid out
//! as PowerToys PowerRename: search and replace with its options at the top, what it applies to
//! and the text formatting below, then every item with its new name (untick one to leave it),
//! and a Help panel with the variables. Nothing is renamed until Apply. The names come from
//! `explorer/batch_rename.rs`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    Subscription, Window, actions, div, prelude::*, px,
};
use rust_i18n::t;

use crate::explorer::batch_rename::{
    Case, Item, Problem, Row, Rules, Scope, gather, plan, renames,
};
use crate::net_dialog::{field, label};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(batch_rename, [BatchRenameCancel]);

const CONTEXT: &str = "BatchRename";

/// Rows drawn at most.
const SHOWN: usize = 500;
/// Items gathered from subfolders at most.
const GATHER_CAP: usize = 20_000;

/// Turns a time into local (year, month, day, hour, minute, second).
pub(crate) type LocalTime = Arc<dyn Fn(SystemTime) -> Option<[u16; 6]> + Send + Sync>;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", BatchRenameCancel, Some(CONTEXT))]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BatchRenameEvent {
    /// Rename these (in this order), then select these final names.
    Submit(Vec<(PathBuf, String)>, Vec<String>),
    Closed,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "The dialog's own switches, each on its own"
)]
pub(crate) struct BatchRenameDialog {
    /// The selection as given.
    selected: Vec<(PathBuf, bool)>,
    items: Vec<Item>,
    /// Subfolders were gathered into `items`.
    gathered: bool,
    local: LocalTime,
    search: Entity<TextInput>,
    replace: Entity<TextInput>,
    rules: Rules,
    unticked: HashSet<PathBuf>,
    rows: Vec<Row>,
    /// The regular expression doesn't compile: why.
    error: Option<String>,
    /// Show only the items whose name changes.
    only_renamed: bool,
    help: bool,
    /// What the Help panel last copied.
    copied: Option<&'static str>,
    leaving: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BatchRenameEvent> for BatchRenameDialog {}

impl Focusable for BatchRenameDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn created(path: &std::path::Path, local: &LocalTime) -> Option<[u16; 6]> {
    let meta = std::fs::metadata(path).ok()?;
    local(meta.created().or_else(|_| meta.modified()).ok()?)
}

impl BatchRenameDialog {
    pub(crate) fn new(
        selected: Vec<(PathBuf, bool)>,
        local: LocalTime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search =
            cx.new(|cx| TextInput::new(t!("batch_rename.find_hint").into_owned(), cx).key_stop());
        let replace = cx
            .new(|cx| TextInput::new(t!("batch_rename.replace_hint").into_owned(), cx).key_stop());
        let subscriptions = vec![
            cx.subscribe_in(&search, window, Self::on_input),
            cx.subscribe_in(&replace, window, Self::on_input),
        ];
        window.focus(&search.focus_handle(cx), cx);
        let items = selected
            .iter()
            .map(|(path, is_dir)| Item {
                path: path.clone(),
                is_dir: *is_dir,
                depth: 0,
                created: created(path, &local),
            })
            .collect();
        let mut this = Self {
            selected,
            items,
            gathered: false,
            local,
            search,
            replace,
            rules: Rules {
                match_all: true,
                ..Rules::default()
            },
            unticked: HashSet::new(),
            rows: Vec::new(),
            error: None,
            only_renamed: false,
            help: false,
            copied: None,
            leaving: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.update_rows(cx);
        this
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.rules.search = self.search.read(cx).text().to_owned();
        self.rules.replace = self.replace.read(cx).text().to_owned();
        if self.rules.subfolders && !self.gathered {
            self.gathered = true;
            let local = Arc::clone(&self.local);
            self.items = gather(&self.selected, GATHER_CAP)
                .into_iter()
                .map(|(path, is_dir, depth)| Item {
                    created: created(&path, &local),
                    path,
                    is_dir,
                    depth,
                })
                .collect();
        }
        match plan(&self.items, &self.rules, &self.unticked, &|p| p.exists()) {
            Ok(rows) => {
                self.rows = rows;
                self.error = None;
            }
            Err(why) => {
                let no_search = Rules {
                    search: String::new(),
                    ..self.rules.clone()
                };
                self.rows = plan(&self.items, &no_search, &self.unticked, &|p| p.exists())
                    .unwrap_or_default();
                self.error = Some(why);
            }
        }
        cx.notify();
    }

    fn on_input(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.submit(cx),
            InputEvent::Cancel => self.cancel(cx),
            InputEvent::Changed => self.update_rows(cx),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.leaving || self.error.is_some() {
            return;
        }
        let Some(order) = renames(&self.rows) else {
            return;
        };
        if order.is_empty() {
            return;
        }
        let finals = self
            .rows
            .iter()
            .filter(|r| r.changes() && r.depth == 0)
            .map(|r| r.new.clone())
            .collect();
        self.leaving = true;
        cx.emit(BatchRenameEvent::Submit(order, finals));
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        cx.emit(BatchRenameEvent::Closed);
    }

    /// A check box that changes a rule.
    fn rule_box(
        id: &'static str,
        text: String,
        on: bool,
        change: fn(&mut Rules, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        crate::components::Checkbox::new(id, text, on)
            .key_stop()
            .on_toggle(move |on, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    change(&mut this.rules, on);
                    this.update_rows(cx);
                });
            })
            .into_any_element()
    }

    /// A row of segments, one of them chosen.
    fn choice<T: Copy + PartialEq + 'static>(
        id: &'static str,
        options: Vec<(T, String)>,
        current: T,
        pick: fn(&mut Self, T),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::components::{Segmented, segment};
        options
            .into_iter()
            .enumerate()
            .fold(Segmented::new().into_div(), |track, (ix, (value, text))| {
                track.child(segment(
                    div()
                        .id((id, ix))
                        .h(theme::h_ctl_sm())
                        .px(theme::s_8())
                        .flex()
                        .items_center()
                        .text_size(theme::fs_12())
                        .cursor_pointer()
                        .child(text)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            pick(this, value);
                            this.update_rows(cx);
                        })),
                    current == value,
                    theme::text_muted(),
                ))
            })
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "PowerRename's options, top to bottom"
    )]
    fn render_rules(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let labelled = |text: String, input: &Entity<TextInput>, cx: &App| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(label(text))
                .child(field(input, window, cx))
        };
        let r = self.rules.clone();
        let line = |label_text: String, control: AnyElement| {
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .child(
                    div()
                        .w(px(120.))
                        .flex_none()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(label_text),
                )
                .child(control)
        };
        let boxes = div()
            .flex()
            .flex_wrap()
            .gap_x(theme::s_16())
            .gap_y(theme::s_6())
            .child(Self::rule_box(
                "batch-rename-regex",
                t!("batch_rename.regex").into_owned(),
                r.regex,
                |r, on| r.regex = on,
                cx,
            ))
            .child(Self::rule_box(
                "batch-rename-match-all",
                t!("batch_rename.match_all").into_owned(),
                r.match_all,
                |r, on| r.match_all = on,
                cx,
            ))
            .child(Self::rule_box(
                "batch-rename-match-case",
                t!("batch_rename.match_case").into_owned(),
                r.match_case,
                |r, on| r.match_case = on,
                cx,
            ))
            .child(Self::rule_box(
                "batch-rename-enumerate",
                t!("batch_rename.enumerate").into_owned(),
                r.enumerate,
                |r, on| r.enumerate = on,
                cx,
            ));
        let include = div()
            .flex()
            .gap(theme::s_16())
            .child(Self::rule_box(
                "batch-rename-files",
                t!("batch_rename.include_files").into_owned(),
                !r.no_files,
                |r, on| r.no_files = !on,
                cx,
            ))
            .child(Self::rule_box(
                "batch-rename-folders",
                t!("batch_rename.include_folders").into_owned(),
                !r.no_folders,
                |r, on| r.no_folders = !on,
                cx,
            ))
            .child(Self::rule_box(
                "batch-rename-subfolders",
                t!("batch_rename.include_subfolders").into_owned(),
                r.subfolders,
                |r, on| r.subfolders = on,
                cx,
            ))
            .into_any_element();
        let scope = Self::choice(
            "batch-rename-scope",
            vec![
                (Scope::Name, t!("batch_rename.scope_name").into_owned()),
                (Scope::Ext, t!("batch_rename.scope_ext").into_owned()),
                (Scope::Both, t!("batch_rename.scope_both").into_owned()),
            ],
            r.scope,
            |this, v| this.rules.scope = v,
            cx,
        );
        let case = Self::choice(
            "batch-rename-case",
            vec![
                (Case::Keep, t!("batch_rename.case_keep").into_owned()),
                (Case::Lower, t!("batch_rename.case_lower").into_owned()),
                (Case::Upper, t!("batch_rename.case_upper").into_owned()),
                (Case::Title, t!("batch_rename.case_title").into_owned()),
                (Case::EachWord, t!("batch_rename.case_each").into_owned()),
            ],
            r.case,
            |this, v| this.rules.case = v,
            cx,
        );
        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .gap(theme::s_12())
                    .child(labelled(
                        t!("batch_rename.find").into_owned(),
                        &self.search,
                        cx,
                    ))
                    .child(labelled(
                        t!("batch_rename.replace").into_owned(),
                        &self.replace,
                        cx,
                    )),
            )
            .child(boxes)
            .child(line(t!("batch_rename.apply_to").into_owned(), scope))
            .child(line(t!("batch_rename.include").into_owned(), include))
            .child(line(t!("batch_rename.case").into_owned(), case))
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .pb(theme::s_4())
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .child(
                div()
                    .flex_1()
                    .child(t!("batch_rename.original").into_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .child(t!("batch_rename.renamed").into_owned()),
            );
        let shown: Vec<Row> = self
            .rows
            .iter()
            .filter(|r| !self.only_renamed || r.changes() || (!r.skipped && r.problem.is_some()))
            .take(SHOWN)
            .cloned()
            .collect();
        let list = div()
            .id("batch-rename-list")
            .h(px(230.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .py(theme::s_4())
            .children(shown.into_iter().enumerate().map(|(ix, row)| {
                let path = row.path.clone();
                let ticked = !self.unticked.contains(&row.path);
                let this = cx.entity().downgrade();
                let tick = crate::components::Checkbox::new(
                    ("batch-rename-tick", ix),
                    row.old.clone(),
                    ticked,
                )
                .on_toggle(move |on, _, cx| {
                    let path = path.clone();
                    let _ = this.update(cx, |this, cx| {
                        if on {
                            this.unticked.remove(&path);
                        } else {
                            this.unticked.insert(path);
                        }
                        this.update_rows(cx);
                    });
                });
                let new_color = if row.problem.is_some() {
                    theme::danger()
                } else {
                    theme::text()
                };
                let new_text = match row.problem {
                    Some(problem) if !row.skipped => {
                        format!("{} ({})", row.new, problem_text(problem))
                    }
                    _ if row.changes() => row.new.clone(),
                    _ => String::new(),
                };
                #[expect(clippy::cast_precision_loss, reason = "An indent of a few levels")]
                let indent = px(14. * row.depth.min(8) as f32);
                div()
                    .px(theme::s_8())
                    .py(theme::s_2())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .text_size(theme::fs_12())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .pl(indent)
                            .child(tick),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(new_color)
                            .child(new_text),
                    )
            }));
        div()
            .flex()
            .flex_col()
            .child(header)
            .child(list)
            .into_any_element()
    }

    /// "Show only renamed items" over the list.
    fn only_renamed_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        crate::components::Checkbox::new(
            "batch-rename-only-renamed",
            t!("batch_rename.only_renamed").into_owned(),
            self.only_renamed,
        )
        .key_stop()
        .on_toggle(move |on, _, cx| {
            let _ = this.update(cx, |this, cx| {
                this.only_renamed = on;
                cx.notify();
            });
        })
        .into_any_element()
    }
}

fn problem_text(problem: Problem) -> String {
    match problem {
        Problem::Empty => t!("batch_rename.problem_empty"),
        Problem::Invalid => t!("batch_rename.problem_invalid"),
        Problem::Duplicate => t!("batch_rename.problem_duplicate"),
        Problem::Taken => t!("batch_rename.problem_taken"),
    }
    .into_owned()
}

/// One worked example of the Help panel: what to type and what it does.
struct Example {
    title: &'static str,
    search: &'static str,
    replace: &'static str,
    regex: bool,
    enumerate: bool,
    scope: Scope,
    case: Case,
    before: &'static str,
    after: &'static str,
}

const fn example(title: &'static str, search: &'static str, replace: &'static str) -> Example {
    Example {
        title,
        search,
        replace,
        regex: false,
        enumerate: false,
        scope: Scope::Name,
        case: Case::Keep,
        before: "",
        after: "",
    }
}

const fn regex(title: &'static str, search: &'static str, replace: &'static str) -> Example {
    Example {
        regex: true,
        ..example(title, search, replace)
    }
}

const fn shows(mut ex: Example, before: &'static str, after: &'static str) -> Example {
    ex.before = before;
    ex.after = after;
    ex
}

const EXAMPLES: [Example; 11] = [
    shows(
        example("batch_rename.ex_replace", "IMG", "Anh"),
        "IMG_001.jpg",
        "Anh_001.jpg",
    ),
    shows(
        example("batch_rename.ex_remove", " - Copy", ""),
        "hoso - Copy.xlsx",
        "hoso.xlsx",
    ),
    shows(
        regex("batch_rename.ex_prefix", "^", "DuAn_"),
        "banve.dwg",
        "DuAn_banve.dwg",
    ),
    shows(
        regex("batch_rename.ex_suffix", "$", "_v2"),
        "banve.dwg",
        "banve_v2.dwg",
    ),
    shows(
        Example {
            enumerate: true,
            ..regex("batch_rename.ex_number", ".*", "BanVe_${start=1,padding=2}")
        },
        "a.dwg, b.dwg, c.dwg",
        "BanVe_01.dwg, BanVe_02.dwg, BanVe_03.dwg",
    ),
    shows(
        Example {
            enumerate: true,
            ..regex("batch_rename.ex_number_front", "^", "${start=1,padding=3}_")
        },
        "matbang.dwg, matdung.dwg",
        "001_matbang.dwg, 002_matdung.dwg",
    ),
    shows(
        regex("batch_rename.ex_date", "^", "$YYYY-$MM-$DD_"),
        "baocao.pdf",
        "2026-12-14_baocao.pdf",
    ),
    shows(
        regex("batch_rename.ex_swap", r"(\w+)_(\d+)", "$2-$1"),
        "plan_12.dwg",
        "12-plan.dwg",
    ),
    shows(
        regex("batch_rename.ex_strip_digits", r"^\d+[_ -]*", ""),
        "01_mat bang.dwg",
        "mat bang.dwg",
    ),
    shows(
        Example {
            scope: Scope::Ext,
            ..example("batch_rename.ex_ext", "jpeg", "jpg")
        },
        "anh.jpeg",
        "anh.jpg",
    ),
    shows(
        Example {
            case: Case::EachWord,
            ..example("batch_rename.ex_case", "", "")
        },
        "mat bang tang 1.dwg",
        "Mat Bang Tang 1.dwg",
    ),
];

/// The symbols of the Help panel, each a chip that copies itself, and what they do.
const SYMBOLS: [(&[&str], &str); 15] = [
    (&[".*"], "batch_rename.help_regex_all"),
    (&["^", "$"], "batch_rename.help_regex_ends"),
    (&[r"(\d+)", "$1"], "batch_rename.help_regex_group"),
    (
        &[r"\d", r"\w", r"\s", r"\d+"],
        "batch_rename.help_regex_classes",
    ),
    (&["${}"], "batch_rename.help_counter"),
    (&["${start=10}"], "batch_rename.help_start"),
    (&["${increment=5}"], "batch_rename.help_increment"),
    (
        &["${padding=3}", "${start=1,increment=1,padding=3}"],
        "batch_rename.help_padding",
    ),
    (&["$YYYY", "$YY"], "batch_rename.help_year"),
    (&["$MM", "$M"], "batch_rename.help_month"),
    (&["$DD", "$D"], "batch_rename.help_day"),
    (&["$hh", "$mm", "$ss"], "batch_rename.help_time"),
    (&["${rstringalnum=6}"], "batch_rename.help_random"),
    (
        &["${rstringdigit=4}", "${rstringalpha=4}"],
        "batch_rename.help_random_digits",
    ),
    // Its key is the user's (`help_panel`).
    (&[], "batch_rename.help_undo"),
];

/// Vietnamese, whatever the app's language: the Help panel's text.
fn vi(key: &str) -> String {
    t!(key, locale = "vi").into_owned()
}

/// A paragraph that wraps.
fn para(text: String) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .whitespace_normal()
        .text_color(theme::text_muted())
        .child(text)
}

fn heading(text: String) -> gpui::Div {
    div()
        .pt(theme::s_6())
        .font_weight(theme::FW_STRONG)
        .text_color(theme::text())
        .child(text)
}

impl BatchRenameDialog {
    /// A symbol or a value: a click puts it on the clipboard.
    fn copy_chip(
        id: (&'static str, usize),
        code: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .px(theme::s_6())
            .rounded(theme::r_4())
            .border_1()
            .border_color(theme::line())
            .bg(theme::surface())
            .text_color(theme::signal())
            .cursor_pointer()
            .hover(|s| s.border_color(theme::signal()))
            .child(code)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.to_owned()));
                this.copied = Some(code);
                cx.notify();
            }))
    }

    /// Puts an example's settings in the dialog and goes back to the list.
    fn use_example(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(ex) = EXAMPLES.get(ix) else {
            return;
        };
        self.search
            .update(cx, |input, cx| input.set_text(ex.search, cx));
        self.replace
            .update(cx, |input, cx| input.set_text(ex.replace, cx));
        self.rules.regex = ex.regex;
        self.rules.enumerate = ex.enumerate;
        self.rules.match_all = true;
        self.rules.scope = ex.scope;
        self.rules.case = ex.case;
        self.help = false;
        self.update_rows(cx);
    }

    /// The Help panel, as PowerRename's cheat sheet: the symbols (a click copies one), then
    /// examples to try. QHFileManager: always in Vietnamese, whatever the app's language.
    #[expect(
        clippy::too_many_lines,
        reason = "The symbols, then the examples, top to bottom"
    )]
    fn help_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut chip_ix = 0;
        let symbols: Vec<AnyElement> = SYMBOLS
            .iter()
            .map(|(codes, key)| {
                let undo = codes
                    .is_empty()
                    .then(|| crate::commands::key_static("undo", cx))
                    .flatten();
                let chips: Vec<_> = codes
                    .iter()
                    .chain(undo.as_ref())
                    .map(|code| {
                        chip_ix += 1;
                        Self::copy_chip(("batch-rename-help-chip", chip_ix), code, cx)
                    })
                    .collect();
                div()
                    .flex()
                    .items_start()
                    .gap(theme::s_12())
                    .child(
                        div()
                            .w(px(200.))
                            .flex_none()
                            .flex()
                            .flex_wrap()
                            .gap(theme::s_4())
                            .children(chips),
                    )
                    .child(para(vi(key)))
                    .into_any_element()
            })
            .collect();
        let examples: Vec<AnyElement> = EXAMPLES
            .iter()
            .enumerate()
            .map(|(ix, ex)| {
                let mut how = vec![];
                if !ex.search.is_empty() || !ex.replace.is_empty() {
                    how.push(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme::s_6())
                            .child(vi("batch_rename.find"))
                            .child(Self::copy_chip(("batch-rename-ex-find", ix), ex.search, cx))
                            .child(vi("batch_rename.replace"))
                            .child(if ex.replace.is_empty() {
                                div()
                                    .id(("batch-rename-ex-empty", ix))
                                    .text_color(theme::text_subtle())
                                    .child(vi("batch_rename.help_empty"))
                            } else {
                                Self::copy_chip(("batch-rename-ex-replace", ix), ex.replace, cx)
                            })
                            .into_any_element(),
                    );
                }
                let mut options = Vec::new();
                if ex.regex {
                    options.push(vi("batch_rename.regex"));
                }
                if ex.enumerate {
                    options.push(vi("batch_rename.enumerate"));
                }
                if ex.scope == Scope::Ext {
                    options.push(format!(
                        "{}: {}",
                        vi("batch_rename.apply_to"),
                        vi("batch_rename.scope_ext")
                    ));
                }
                if ex.case == Case::EachWord {
                    options.push(format!(
                        "{}: {}",
                        vi("batch_rename.case"),
                        vi("batch_rename.case_each")
                    ));
                }
                if !options.is_empty() {
                    how.push(para(format!("✔ {}", options.join("  ·  "))).into_any_element());
                }
                div()
                    .p(theme::s_8())
                    .rounded(theme::r_8())
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::surface())
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .font_weight(theme::FW_STRONG)
                                    .child(format!("{}. {}", ix + 1, vi(ex.title))),
                            )
                            .child(
                                crate::components::Button::new(
                                    ("batch-rename-ex-use", ix),
                                    vi("batch_rename.help_try"),
                                )
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| this.use_example(ix, cx),
                                )),
                            ),
                    )
                    .children(how)
                    .child(
                        para(format!("{}  →  {}", ex.before, ex.after)).text_color(theme::text()),
                    )
                    .into_any_element()
            })
            .collect();
        let copied = self.copied.map(|code| {
            div()
                .text_color(theme::signal())
                .child(t!("batch_rename.help_copied", text = code, locale = "vi").into_owned())
        });
        div()
            .id("batch-rename-help")
            .h(px(300.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .bg(theme::wash())
            .p(theme::s_12())
            .flex()
            .flex_col()
            .gap(theme::s_6())
            .text_size(theme::fs_12())
            .child(para(vi("batch_rename.help_how")))
            .child(heading(vi("batch_rename.help_symbols")))
            .children(copied)
            .children(symbols)
            .child(heading(vi("batch_rename.help_examples")))
            .children(examples)
            .into_any_element()
    }
}

impl Render for BatchRenameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth};
        let considered = self.rows.iter().filter(|r| !r.skipped).count();
        let changing = self.rows.iter().filter(|r| r.changes()).count();
        let problems = self
            .rows
            .iter()
            .filter(|r| !r.skipped && r.problem.is_some())
            .count();
        let ready = problems == 0 && changing > 0 && self.error.is_none();
        let summary = match (&self.error, problems) {
            (Some(why), _) => t!("batch_rename.regex_error", why = why).into_owned(),
            (None, 0) => {
                t!("batch_rename.summary", count = changing, total = considered).into_owned()
            }
            (None, n) => t!("batch_rename.summary_problems", count = n).into_owned(),
        };
        let bad = self.error.is_some() || problems > 0;
        let toolbar = div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::fs_12())
                    .text_color(if bad {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(summary),
            )
            .child(self.only_renamed_box(cx))
            .child(
                Button::new(
                    "batch-rename-help-toggle",
                    if self.help {
                        t!("batch_rename.help_hide", locale = "vi").into_owned()
                    } else {
                        t!("batch_rename.help_show", locale = "vi").into_owned()
                    },
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.help = !this.help;
                    cx.notify();
                })),
            );
        let body = if self.help {
            self.help_panel(cx)
        } else {
            self.render_list(cx)
        };
        let rules = self.render_rules(window, cx);
        Dialog::new(
            "batch-rename",
            t!("batch_rename.title", count = self.selected.len()).into_owned(),
        )
        .width(DialogWidth::Form)
        .w(px(780.))
        .leaving(self.leaving.then(|| "batch-rename-leave".into()))
        .key_context(CONTEXT)
        .focus_scope(&self.focus)
        .on_action(cx.listener(|this, _: &BatchRenameCancel, _, cx| this.cancel(cx)))
        .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.cancel(cx)))
        .child(rules)
        .child(toolbar)
        .child(body)
        .buttons(DialogButtons::new(
            Button::new("batch-rename-cancel", t!("confirm.cancel").into_owned())
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel(cx))),
            Button::new("batch-rename-ok", t!("batch_rename.ok").into_owned())
                .variant(ButtonVariant::Primary)
                .disabled(!ready)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx))),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Every example of the Help panel does what it says.
    #[test]
    fn the_help_examples_are_right() {
        for ex in &EXAMPLES {
            let items: Vec<Item> = ex
                .before
                .split(", ")
                .map(|name| Item {
                    path: PathBuf::from(format!(r"C:\d\{name}")),
                    is_dir: false,
                    depth: 0,
                    created: Some([2026, 12, 14, 9, 0, 0]),
                })
                .collect();
            let rules = Rules {
                search: ex.search.into(),
                replace: ex.replace.into(),
                regex: ex.regex,
                match_all: true,
                enumerate: ex.enumerate,
                scope: ex.scope,
                case: ex.case,
                ..Rules::default()
            };
            let rows = plan(&items, &rules, &HashSet::new(), &|_: &Path| false).unwrap();
            let after: Vec<&str> = rows.iter().map(|r| r.new.as_str()).collect();
            assert_eq!(after.join(", "), ex.after, "{}", ex.title);
        }
    }
}
