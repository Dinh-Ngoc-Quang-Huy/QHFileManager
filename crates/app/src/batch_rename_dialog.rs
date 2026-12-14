//! QHFileManager: the batch rename dialog (Ctrl+M, or "Batch rename…" on a selection). The rules
//! are at the top, the old and new name of every item below them, updated as you type; nothing
//! is renamed until Rename is pressed. The names come from `explorer/batch_rename.rs`.

use std::path::PathBuf;

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    Subscription, Window, actions, div, prelude::*, px,
};
use rust_i18n::t;

use crate::explorer::batch_rename::{Case, Problem, Row, Rules, plan, renames};
use crate::net_dialog::{field, label};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(batch_rename, [BatchRenameCancel]);

const CONTEXT: &str = "BatchRename";

/// Rows shown in the list at most; the count says how many there are.
const SHOWN: usize = 500;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", BatchRenameCancel, Some(CONTEXT))]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BatchRenameEvent {
    /// Rename these (in this order), then select these final names.
    Submit(Vec<(PathBuf, String)>, Vec<String>),
    /// Cancelled or closed.
    Closed,
}

/// The dialog's text boxes, in the order Tab goes through them.
struct Inputs {
    find: Entity<TextInput>,
    replace: Entity<TextInput>,
    prefix: Entity<TextInput>,
    suffix: Entity<TextInput>,
    start: Entity<TextInput>,
    digits: Entity<TextInput>,
}

pub(crate) struct BatchRenameDialog {
    items: Vec<(PathBuf, bool)>,
    inputs: Inputs,
    match_case: bool,
    number: bool,
    case: Case,
    rows: Vec<Row>,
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

impl BatchRenameDialog {
    pub(crate) fn new(
        items: Vec<(PathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let make = |placeholder: String, text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut input = TextInput::new(placeholder, cx);
                input.set_text(text.to_owned(), cx);
                input
            })
        };
        let inputs = Inputs {
            find: make(t!("batch_rename.find_hint").into_owned(), "", cx),
            replace: make(t!("batch_rename.replace_hint").into_owned(), "", cx),
            prefix: make(String::new(), "", cx),
            suffix: make(String::new(), "", cx),
            start: make("1".into(), "1", cx),
            digits: make(t!("batch_rename.digits_auto").into_owned(), "", cx),
        };
        let subscriptions = [
            &inputs.find,
            &inputs.replace,
            &inputs.prefix,
            &inputs.suffix,
            &inputs.start,
            &inputs.digits,
        ]
        .into_iter()
        .map(|input| cx.subscribe_in(input, window, Self::on_input))
        .collect();
        window.focus(&inputs.find.focus_handle(cx), cx);
        let mut this = Self {
            items,
            inputs,
            match_case: false,
            number: false,
            case: Case::Keep,
            rows: Vec::new(),
            leaving: false,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.update_rows(cx);
        this
    }

    fn rules(&self, cx: &App) -> Rules {
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_owned();
        Rules {
            find: text(&self.inputs.find),
            replace: text(&self.inputs.replace),
            match_case: self.match_case,
            prefix: text(&self.inputs.prefix),
            suffix: text(&self.inputs.suffix),
            number: self.number,
            start: text(&self.inputs.start).trim().parse().unwrap_or(1),
            digits: text(&self.inputs.digits)
                .trim()
                .parse::<usize>()
                .unwrap_or(0)
                .min(9),
            case: self.case,
        }
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let rules = self.rules(cx);
        self.rows = plan(&self.items, &rules, &|path| path.exists());
        cx.notify();
    }

    /// Enter renames, Esc cancels, typing updates the list.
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
        if self.leaving {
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
            .filter(|r| r.changes())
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

/// A labelled text box.
fn labelled(text: String, input: &Entity<TextInput>, window: &Window, cx: &App) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .child(label(text))
        .child(field(input, window, cx))
}

impl Render for BatchRenameDialog {
    #[expect(
        clippy::too_many_lines,
        reason = "The dialog's rules and its list, top to bottom"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{
            Button, ButtonVariant, Checkbox, Dialog, DialogButtons, DialogWidth, Segmented, segment,
        };
        let changing = self.rows.iter().filter(|r| r.changes()).count();
        let problems = self.rows.iter().filter(|r| r.problem.is_some()).count();
        let ready = problems == 0 && changing > 0;
        let row_two =
            |a: gpui::Div, b: gpui::Div| div().flex().gap(theme::s_12()).child(a).child(b);

        let cases = [
            (Case::Keep, t!("batch_rename.case_keep")),
            (Case::Lower, t!("batch_rename.case_lower")),
            (Case::Upper, t!("batch_rename.case_upper")),
            (Case::Title, t!("batch_rename.case_title")),
        ];
        let case_choice = cases.into_iter().enumerate().fold(
            Segmented::new().into_div(),
            |track, (ix, (case, text))| {
                let on = self.case == case;
                track.child(segment(
                    div()
                        .id(("batch-rename-case", ix))
                        .h(theme::h_ctl_sm())
                        .px(theme::s_12())
                        .flex()
                        .items_center()
                        .text_size(theme::fs_12())
                        .cursor_pointer()
                        .child(text.into_owned())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.case = case;
                            this.update_rows(cx);
                        })),
                    on,
                    theme::text_muted(),
                ))
            },
        );

        let number_row = div()
            .flex()
            .items_end()
            .gap(theme::s_12())
            .child(
                div().pb(theme::s_6()).child(
                    Checkbox::new(
                        "batch-rename-number",
                        t!("batch_rename.number").into_owned(),
                        self.number,
                    )
                    .key_stop()
                    .on_toggle({
                        let this = cx.entity().downgrade();
                        move |on, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.number = on;
                                this.update_rows(cx);
                            });
                        }
                    }),
                ),
            )
            .child(labelled(
                t!("batch_rename.start").into_owned(),
                &self.inputs.start,
                window,
                cx,
            ))
            .child(labelled(
                t!("batch_rename.digits").into_owned(),
                &self.inputs.digits,
                window,
                cx,
            ));

        let list = div()
            .id("batch-rename-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .py(theme::s_4())
            .children(self.rows.iter().take(SHOWN).map(|row| {
                let changed = row.new != row.old;
                div()
                    .px(theme::s_12())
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
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(theme::text_muted())
                            .child(row.old.clone()),
                    )
                    .child(div().text_color(theme::text_subtle()).child("→"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(if row.problem.is_some() {
                                theme::danger()
                            } else if changed {
                                theme::text()
                            } else {
                                theme::text_subtle()
                            })
                            .child(match row.problem {
                                Some(problem) => format!("{} ({})", row.new, problem_text(problem)),
                                None => row.new.clone(),
                            }),
                    )
            }));

        let summary = if problems > 0 {
            t!("batch_rename.summary_problems", count = problems).into_owned()
        } else {
            t!(
                "batch_rename.summary",
                count = changing,
                total = self.rows.len()
            )
            .into_owned()
        };

        Dialog::new(
            "batch-rename",
            t!("batch_rename.title", count = self.items.len()).into_owned(),
        )
        .width(DialogWidth::Form)
        .leaving(self.leaving.then(|| "batch-rename-leave".into()))
        .key_context(CONTEXT)
        .focus_scope(&self.focus)
        .on_action(cx.listener(|this, _: &BatchRenameCancel, _, cx| this.cancel(cx)))
        .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.cancel(cx)))
        .child(row_two(
            labelled(
                t!("batch_rename.find").into_owned(),
                &self.inputs.find,
                window,
                cx,
            ),
            labelled(
                t!("batch_rename.replace").into_owned(),
                &self.inputs.replace,
                window,
                cx,
            ),
        ))
        .child(
            Checkbox::new(
                "batch-rename-match-case",
                t!("batch_rename.match_case").into_owned(),
                self.match_case,
            )
            .key_stop()
            .on_toggle({
                let this = cx.entity().downgrade();
                move |on, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.match_case = on;
                        this.update_rows(cx);
                    });
                }
            }),
        )
        .child(row_two(
            labelled(
                t!("batch_rename.prefix").into_owned(),
                &self.inputs.prefix,
                window,
                cx,
            ),
            labelled(
                t!("batch_rename.suffix").into_owned(),
                &self.inputs.suffix,
                window,
                cx,
            ),
        ))
        .child(number_row)
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_12())
                .child(label(t!("batch_rename.case").into_owned()))
                .child(case_choice),
        )
        .child(list)
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(if problems > 0 {
                    theme::danger()
                } else {
                    theme::text_muted()
                })
                .child(summary),
        )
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
