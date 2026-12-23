//! QHFileManager: "Manage tags": the colour tags of folders (`labels.rs`), each with its name and
//! colour, to rename, recolour, add or take out. Nothing changes until Save.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding,
    Subscription, Window, actions, div, prelude::*,
};
use rust_i18n::t;

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::labels::{Label, PALETTE};
use crate::net_dialog::field;
use crate::settings::SettingsStore;
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

actions!(labels_dialog, [LabelsCancel]);

const CONTEXT: &str = "LabelsDialog";

/// Tags at most: the submenu stays a glance.
const MOST: usize = 20;
/// Longest name, in characters.
const NAME_MAX: usize = 40;

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", LabelsCancel, Some(CONTEXT))]);
}

/// The dialog closed; what was saved is in the settings.
pub(crate) struct LabelsClosed;

struct EditedLabel {
    label: Label,
    input: Entity<TextInput>,
    /// The colours: one stop of the keyboard, the arrows pick.
    colors: FocusHandle,
    _events: Subscription,
}

pub(crate) struct LabelsDialog {
    rows: Vec<EditedLabel>,
    /// The id the next new tag gets: never one a folder may still have.
    next: u32,
    leaving: bool,
    focus: FocusHandle,
}

impl EventEmitter<LabelsClosed> for LabelsDialog {}

impl Focusable for LabelsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LabelsDialog {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = SettingsStore::global(cx);
        let labels = store.read(cx).settings.folder_labels.clone();
        let next = labels.iter().map(|label| label.id).max().unwrap_or(0) + 1;
        let focus = cx.focus_handle();
        let mut this = Self {
            rows: Vec::with_capacity(labels.len()),
            // The four that come with the app keep their numbers, taken out or not.
            next: next.max(5),
            leaving: false,
            focus,
        };
        for label in labels {
            let name = label.shown();
            this.push(label, &name, window, cx);
        }
        match this.rows.first() {
            Some(row) => window.focus(&row.input.focus_handle(cx), cx),
            None => window.focus(&this.focus, cx),
        }
        this
    }

    fn push(&mut self, label: Label, name: &str, window: &Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(t!("labels.name").into_owned(), cx).key_stop();
            input.set_max_len(NAME_MAX);
            input.set_text(name.to_owned(), cx);
            input
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Confirm => this.save(cx),
                    InputEvent::Cancel => this.close(cx),
                    InputEvent::Changed => cx.notify(),
                },
            );
        self.rows.push(EditedLabel {
            label,
            input,
            colors: cx.focus_handle().tab_stop(true),
            _events: events,
        });
    }

    /// A new tag, in the first colour none has yet, its name box ready to type in.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.len() >= MOST {
            return;
        }
        let used = |color: &u32| self.rows.iter().any(|row| row.label.color == *color);
        let color = PALETTE
            .into_iter()
            .find(|color| !used(color))
            .unwrap_or(PALETTE[self.rows.len() % PALETTE.len()]);
        let label = Label {
            id: self.next,
            name: String::new(),
            color,
        };
        self.next += 1;
        self.push(label, "", window, cx);
        if let Some(row) = self.rows.last() {
            window.focus(&row.input.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.rows.len() {
            self.rows.remove(ix);
            // The button that had the keyboard is gone.
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.leaving {
            return;
        }
        let labels: Vec<Label> = self
            .rows
            .iter()
            .map(|row| row.label.clone().named(row.input.read(cx).text()))
            .collect();
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|settings| settings.set_labels(labels), cx);
        });
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.leaving {
            self.leaving = true;
            cx.emit(LabelsClosed);
        }
    }

    fn recolor(&mut self, ix: usize, color: u32, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get_mut(ix) {
            row.label.color = color;
            cx.notify();
        }
    }

    /// The colours to pick from, the tag's ringed: one radio group, whose arrows pick.
    fn colors(ix: usize, row: &EditedLabel, cx: &mut Context<Self>) -> AnyElement {
        use crate::keynav::KeyStop as _;
        let color = row.label.color;
        let name = match row.input.read(cx).text().trim() {
            "" => t!("labels.name").into_owned(),
            name => name.to_owned(),
        };
        div()
            .id(("label-colors", ix))
            .a11y(gpui::Role::RadioGroup, name)
            .track_focus(&row.colors)
            .key_stop()
            .rounded(theme::r_8())
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let last = PALETTE.len() - 1;
                let at = PALETTE.iter().position(|c| *c == color).unwrap_or(0);
                let to = match event.keystroke.key.as_str() {
                    "left" | "up" => at.checked_sub(1).unwrap_or(last),
                    "right" | "down" => (at + 1) % PALETTE.len(),
                    "home" => 0,
                    "end" => last,
                    // As in the name's box.
                    "enter" => {
                        cx.stop_propagation();
                        return this.save(cx);
                    }
                    _ => return,
                };
                cx.stop_propagation();
                this.recolor(ix, PALETTE[to], cx);
            }))
            .flex()
            .flex_none()
            .gap(theme::s_4())
            .children(PALETTE.into_iter().enumerate().map(|(n, choice)| {
                let picked = choice == color;
                div()
                    .id(("label-color", ix * PALETTE.len() + n))
                    .debug_selector(move || format!("label-color-{ix}-{n}"))
                    .a11y_lazy(gpui::Role::RadioButton, || {
                        crate::settings::Accent::hex(choice)
                    })
                    .aria_toggled(crate::a11y::toggled(picked))
                    .flex_none()
                    .p(theme::s_2())
                    .rounded(theme::R_FULL)
                    .border_2()
                    .border_color(if picked {
                        theme::text()
                    } else {
                        theme::clear()
                    })
                    .cursor_pointer()
                    .child(
                        div()
                            .size(theme::s_16())
                            .rounded(theme::R_FULL)
                            .bg(gpui::rgb(choice)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.recolor(ix, choice, cx);
                    }))
            }))
            .into_any_element()
    }

    /// Every tag on a line: its name, its colours, and taking it out.
    fn lines(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.rows
            .iter()
            .enumerate()
            .map(|(ix, row)| {
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(field(&row.input, window, cx)),
                    )
                    .child(Self::colors(ix, row, cx))
                    .child(
                        crate::components::IconButton::new(
                            ("label-remove", ix),
                            Icon::Trash,
                            t!("labels.delete"),
                        )
                        .key_stop()
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| this.remove(ix, window, cx),
                        )),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for LabelsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth};
        let lines = self.lines(window, cx);
        Dialog::new("labels", t!("labels.manage_title").into_owned())
            .width(DialogWidth::Form)
            .w(theme::scaled_px(620.))
            .leaving(self.leaving.then(|| "labels-leave".into()))
            .key_context(CONTEXT)
            .focus_scope(&self.focus)
            .on_action(cx.listener(|this, _: &LabelsCancel, _, cx| this.close(cx)))
            .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| this.close(cx)))
            .message(t!("labels.manage_desc").into_owned())
            .child(
                div()
                    .id("labels-list")
                    .max_h(theme::scaled_px(360.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .children(lines),
            )
            .child(
                div().flex().child(
                    Button::new("label-add", t!("labels.add").into_owned())
                        .icon(Icon::Plus)
                        .disabled(self.rows.len() >= MOST)
                        .key_stop()
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, window, cx| this.add(window, cx)),
                        ),
                ),
            )
            .buttons(DialogButtons::new(
                Button::new("labels-cancel", t!("confirm.cancel").into_owned())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
                Button::new("labels-save", t!("labels.save").into_owned())
                    .variant(ButtonVariant::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx))),
            ))
    }
}
