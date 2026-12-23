//! Dual-pane mode (Settings › Tabs and sidebar): the window is split into a left and a right
//! side, like a two-panel file manager. Each side has its own tabs, in its own strip above it,
//! and shows its own tab; the side the keyboard is on is the active tab's.
//!
//! Every tab belongs to one side ([`Tab::side`]). The window's tabs stay one list, so pinning,
//! renaming, closing, reopening and saving them work as they do with one strip; only what is
//! drawn and where a new tab goes follow the sides. Each side always has at least one tab: the
//! last one can't be closed, and a side left empty gets one.

use std::path::Path;
use std::time::Instant;

use gpui::{
    AnyElement, App, ClickEvent, Context, MouseButton, MouseDownEvent, MouseMoveEvent, Window, div,
    prelude::*, px,
};
use rust_i18n::t;

use super::{DraggedTab, OpenPalette, Tab, Workspace, tabstrip};
use crate::a11y::A11yExt as _;
use crate::explorer::PaneInfo;
use crate::splitter::{DragEnd, Splitter};
use crate::theme;

/// The two sides: left and right.
pub(super) const SIDES: [u8; 2] = [0, 1];

/// Dual-pane state of the window, apart from the tabs' own sides.
pub(super) struct Dual {
    /// Width fraction of the left side.
    pub(super) ratio: f32,
    /// The tab each side shows (its id); the active tab's side shows the active tab.
    pub(super) shown: [Option<u64>; 2],
}

impl Default for Dual {
    fn default() -> Self {
        Self {
            ratio: 0.5,
            shown: [None, None],
        }
    }
}

/// Whether dual-pane mode is on (a setting).
pub(super) fn on(cx: &App) -> bool {
    cx.try_global::<crate::settings::GlobalSettings>()
        .is_some_and(|g| g.0.read(cx).settings.dual_pane)
}

impl Workspace {
    /// The side the keyboard is on: the active tab's.
    pub(super) fn focused_side(&self) -> u8 {
        self.tabs.get(self.active).map_or(0, |t| t.side)
    }

    /// The index of the tab `side` shows (`None` before the first sync).
    pub(super) fn shown_tab(&self, side: u8) -> Option<usize> {
        let id = self.dual.shown[usize::from(side.min(1))]?;
        self.tabs.iter().position(|t| t.id == id)
    }

    /// The tabs on `side`, in order.
    fn side_tabs(&self, side: u8) -> impl Iterator<Item = usize> + '_ {
        (0..self.tabs.len()).filter(move |&ix| self.tabs[ix].side == side)
    }

    /// Before each frame in dual-pane mode: a split tab becomes a tab on each side, a side
    /// without tabs gets one on the active folder, and each side shows one of its own tabs.
    pub(super) fn sync_dual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !on(cx) || self.tabs.is_empty() {
            return;
        }
        let mut changed = false;
        // A split tab's right pane goes to a tab of its own on the other side.
        let mut ix = 0;
        while ix < self.tabs.len() {
            if self.tabs[ix].is_split() {
                let tab = &mut self.tabs[ix];
                let pane = tab.panes.remove(1);
                tab.active_pane = 0;
                tab.synced = false;
                let side = tab.side;
                if tab.compare.take().is_some() {
                    tab.panes[0]
                        .view
                        .update(cx, |e, cx| e.set_compare(None, cx));
                    pane.view.update(cx, |e, cx| e.set_compare(None, cx));
                }
                let mut moved = Tab::new(pane);
                moved.side = 1 - side.min(1);
                self.tabs.insert(ix + 1, moved);
                if self.active > ix {
                    self.active += 1;
                }
                changed = true;
            }
            ix += 1;
        }
        for side in SIDES {
            if self.side_tabs(side).next().is_none() {
                let path = self.current_dir(cx);
                let pane = self.make_pane(path, None, Instant::now(), window, cx);
                let mut tab = Tab::new(pane);
                tab.side = side;
                self.tabs.push(tab);
                changed = true;
            }
        }
        let focused = self.focused_side();
        self.dual.shown[usize::from(focused)] = self.tabs.get(self.active).map(|t| t.id);
        for side in SIDES {
            let valid = self
                .shown_tab(side)
                .is_some_and(|ix| self.tabs[ix].side == side);
            if !valid {
                let first = self.side_tabs(side).next().map(|ix| self.tabs[ix].id);
                self.dual.shown[usize::from(side)] = first;
            }
        }
        if changed {
            // Explorer::new focuses its own list; the keyboard stays on the active tab.
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// The side a tab opened now goes to: the active one.
    pub(super) fn new_tab_side(&self, cx: &App) -> u8 {
        if on(cx) { self.focused_side() } else { 0 }
    }

    /// Dual-pane mode: whether tab `ix` is the last on its side, which stays open.
    pub(super) fn last_on_side(&self, ix: usize, cx: &App) -> bool {
        on(cx)
            && self
                .tabs
                .get(ix)
                .is_some_and(|t| self.side_tabs(t.side).count() <= 1)
    }

    /// After tab `closed_side`'s tab closed: the active tab is one on the same side (the one it
    /// showed before, or its nearest), so closing a tab doesn't move the keyboard across.
    pub(super) fn stay_on_side(&mut self, closed_side: u8, at: usize, cx: &App) {
        if !on(cx)
            || self
                .tabs
                .get(self.active)
                .is_some_and(|t| t.side == closed_side)
        {
            return;
        }
        let before = (0..at.min(self.tabs.len()))
            .rev()
            .find(|&ix| self.tabs[ix].side == closed_side);
        let after = (at..self.tabs.len()).find(|&ix| self.tabs[ix].side == closed_side);
        if let Some(ix) = before.or(after) {
            self.active = ix;
        }
    }

    /// Ctrl+Tab and Ctrl+Shift+Tab in dual-pane mode: the next or previous tab on the active
    /// side. `None` when the mode is off.
    pub(super) fn side_step(&self, forward: bool, cx: &App) -> Option<usize> {
        if !on(cx) {
            return None;
        }
        let side = self.focused_side();
        let tabs: Vec<usize> = self.side_tabs(side).collect();
        let at = tabs.iter().position(|&ix| ix == self.active)?;
        let n = tabs.len();
        Some(
            tabs[if forward {
                (at + 1) % n
            } else {
                (at + n - 1) % n
            }],
        )
    }

    /// The other side comes forward with the keyboard (Tab between the panes, F6 on a pane).
    pub(super) fn focus_other_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let other = 1 - self.focused_side().min(1);
        if let Some(ix) = self.shown_tab(other) {
            self.activate(ix, window, cx);
        }
    }

    /// "Open in the other pane" in dual-pane mode: the other side's tab goes to `path` and takes
    /// the keyboard.
    pub(super) fn open_on_other_side(
        &mut self,
        tab_ix: usize,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other = 1 - self.tabs.get(tab_ix).map_or(0, |t| t.side.min(1));
        if let Some(ix) = self.shown_tab(other) {
            let view = self.tabs[ix].view().clone();
            view.update(cx, |e, cx| e.navigate(path, arke_core::NavKind::New, cx));
            self.activate(ix, window, cx);
        }
    }

    /// Moves tab `ix` to `side`, where it comes to the front with the keyboard. The side it left
    /// keeps a tab (`sync_dual` adds one when it was the last).
    pub(super) fn move_tab_to_side(
        &mut self,
        ix: usize,
        side: u8,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        if tab.side == side {
            self.activate(ix, window, cx);
            return;
        }
        tab.side = side;
        self.activate(ix, window, cx);
    }

    /// Before paint in dual-pane mode: the two tabs shown get their layout as the sides of a
    /// split (each its own row with Up and the path, the other side as the copy target), and
    /// the active side hosts the preview. Returns `false` when the mode is off.
    pub(super) fn sync_dual_panes(&mut self, cx: &mut Context<Self>) -> bool {
        if !on(cx) {
            return false;
        }
        let (Some(left), Some(right)) = (self.shown_tab(0), self.shown_tab(1)) else {
            return false;
        };
        let views = [
            self.tabs[left].view().clone(),
            self.tabs[right].view().clone(),
        ];
        let focused = usize::from(self.focused_side().min(1));
        let active = views[focused].read(cx);
        let shared = if active.display.preview_pane && !active.columns_active() {
            let mins = [0, 1].map(|i| views[i].read(cx).bare_list_width());
            let wants = [0, 1].map(|i| views[i].read(cx).comfy_list_width());
            crate::explorer::shared_preview(
                self.last_viewport_width,
                self.panes_width_hint(),
                self.dual.ratio,
                mins,
                wants,
                crate::prefs::preview_width(),
                crate::prefs::preview_room(),
            )
        } else {
            None
        };
        let reserve = shared.map_or(px(0.), crate::explorer::SharedPreview::reserve);
        let paths: Vec<Option<std::path::PathBuf>> = views
            .iter()
            .map(|v| v.read(cx).current_path().map(Path::to_path_buf))
            .collect();
        for (i, view) in views.iter().enumerate() {
            let info = PaneInfo {
                split: true,
                active: i == focused,
                peer: paths[1 - i].clone(),
                synced: false,
                syncable: false,
                comparing: false,
                pair_toggles: false,
                right: i == 1,
                share: if i == 0 {
                    self.dual.ratio
                } else {
                    1. - self.dual.ratio
                },
                reserve,
                trailing: shared.is_some() && i == 1,
                preview_host: shared.filter(|_| i == focused),
            };
            view.update(cx, |e, cx| e.set_pane_info(info, cx));
        }
        self.shared_preview = shared;
        true
    }

    /// The two sides with the divider between them, and the preview of the active side over the
    /// right one's end.
    pub(super) fn render_dual_area(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on(cx) {
            return None;
        }
        let (left, right) = (self.shown_tab(0)?, self.shown_tab(1)?);
        let gap = theme::paper_gap();
        let reserve = self
            .shared_preview
            .map_or(px(0.), crate::explorer::SharedPreview::reserve);
        let shared = self.shared_preview.and_then(|shared| {
            let host = self.active_view().clone();
            let preview = host.update(cx, |e, cx| e.render_shared_preview(window, cx))?;
            Some(
                div()
                    .absolute()
                    .top_0()
                    .bottom(gap)
                    .right(gap)
                    .w(shared.width)
                    .child(preview),
            )
        });
        Some(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div()
                        .h_full()
                        .w((self.panes_width_hint() - reserve) * self.dual.ratio)
                        .flex_none()
                        .child(self.tabs[left].view().clone()),
                )
                .child(self.dual_gutter(cx))
                .child(
                    div()
                        .h_full()
                        .flex_1()
                        .min_w_0()
                        .child(self.tabs[right].view().clone()),
                )
                .children(shared)
                .into_any_element(),
        )
    }

    /// The divider between the sides: drag to size them, double-click for half and half.
    fn dual_gutter(&self, cx: &mut Context<Self>) -> gpui::Div {
        let gap = theme::paper_gap();
        let hit = div()
            .absolute()
            .top_0()
            .bottom(gap)
            .left(-gap / 2. - theme::s_6())
            .w(theme::s_12())
            .flex()
            .items_center()
            .justify_center();
        let pill = div()
            .w(crate::theme::scaled_px(3.))
            .h(theme::s_32() + theme::s_8())
            .rounded(theme::R_FULL)
            .bg(theme::line_strong());
        let handle = Splitter::new("dual-gutter", gpui::CursorStyle::ResizeColumn)
            .round(true)
            .dragging(self.dividers.panes)
            .on_start(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.dividers.panes = true;
                cx.notify();
            }))
            .on_double_click(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.dual.ratio = 0.5;
                cx.notify();
            }))
            .on_drag(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                this.drag_dual_gutter(e.position.x, window, cx);
            }))
            .on_end(cx.listener(|this, _: &DragEnd, _, cx| {
                if std::mem::take(&mut this.dividers.panes) {
                    cx.notify();
                }
            }))
            .render(hit, pill);
        div().relative().w(px(0.)).h_full().child(handle)
    }

    /// The divider between the sides moved: each keeps at least a third of the room.
    fn drag_dual_gutter(&mut self, x: gpui::Pixels, window: &Window, cx: &mut Context<Self>) {
        let reserve = self
            .shared_preview
            .map_or(px(0.), crate::explorer::SharedPreview::reserve);
        let width = window.viewport_size().width - theme::sidebar_width() - reserve;
        if width <= px(0.) {
            return;
        }
        let ratio = (x - theme::sidebar_width()) / width;
        self.dual.ratio = ratio.clamp(0.2, 0.8);
        cx.notify();
    }

    /// The row of tab strips under the title row in dual-pane mode: the left side's tabs over
    /// the left side, the right side's over the right one, split where the sides are.
    pub(super) fn render_dual_strips(&self, cx: &mut Context<Self>) -> AnyElement {
        let reserve = self
            .shared_preview
            .map_or(px(0.), crate::explorer::SharedPreview::reserve);
        let left_w = (self.panes_width_hint() - reserve) * self.dual.ratio;
        div()
            .id("dual-strips")
            .debug_selector(|| "dual-strips".to_owned())
            .h(theme::h_bar())
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .child(self.render_side_strip(0, cx).w(left_w).flex_none())
            .child(self.render_side_strip(1, cx).flex_1().min_w_0())
            .into_any_element()
    }

    /// The window's title row in dual-pane mode with the tabs in the title bar: each side's tabs
    /// over its pane, then a strip of drag area, the operations button and the window buttons.
    pub(super) fn render_dual_title(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let ops = self
            .active_view()
            .clone()
            .update(cx, |e, cx| e.render_title_ops(window, cx));
        let caption_w = theme::h_ctl() * 3. + theme::s_2() * 2. + theme::s_8() * 2.;
        div()
            .id("title-row")
            .debug_selector(|| "title-row".to_owned())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .h(theme::h_bar())
            .children(Self::title_bands(caption_w, cx))
            .when(theme::sidebar_gone(), |d| d.child(Self::window_lead(cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_dual_strips(cx)),
            )
            .child(
                super::drag_area("title-drag", cx)
                    .debug_selector(|| "title-drag".to_owned())
                    .flex_none()
                    .w(theme::s_32())
                    .h_full(),
            )
            .children(ops)
            .child(crate::explorer::caption_buttons(window))
            .child(
                super::drag_area("title-end", cx)
                    .debug_selector(|| "title-end".to_owned())
                    .w(theme::s_8())
                    .h_full(),
            )
            .into_any_element()
    }

    /// The tabs of [`Self::render_side_strip`].
    fn side_strip_tabs(&self, side: u8, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let focused = self.focused_side() == side;
        let shown = self.shown_tab(side);
        self.side_tabs(side)
            .map(|ix| {
                let pinned = self.tabs[ix].pinned;
                // The tab the other side shows: marked under its title, as the side's own.
                let mark = !focused && Some(ix) == shown;
                let strip_close = self.strip_close_shown(ix);
                let chip = self
                    .sidebar
                    .update(cx, |s, cx| s.render_tab(ix, strip_close, cx));
                div()
                    .relative()
                    .when(pinned, |d| {
                        d.w(crate::theme::scaled_px(tabstrip::PINNED_TAB_W))
                            .flex_none()
                    })
                    .when(!pinned, |d| {
                        d.w(self.unpinned_tab_width())
                            .min_w(crate::theme::scaled_px(tabstrip::TITLE_TAB_MIN_W * 2.))
                            .flex_shrink(1.)
                    })
                    .child(chip)
                    .when(mark, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(theme::s_8())
                                .right(theme::s_8())
                                .h(crate::theme::scaled_px(2.))
                                .rounded(theme::R_FULL)
                                .bg(theme::signal_line()),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// "+" after the tabs of `side`.
    fn side_new_tab(side: u8, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(("dual-new-tab", usize::from(side)))
            .a11y_button(t!("sidebar.new_tab"))
            .size(theme::h_ctl())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::r_8())
            .cursor_pointer()
            .hover(|s| s.bg(theme::wash_strong()))
            .child(
                gpui::svg()
                    .path(crate::assets::Icon::Plus.path())
                    .size(theme::icon())
                    .text_color(theme::text_muted()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                // The new tab goes to this side: it comes forward first.
                if this.focused_side() != side
                    && let Some(ix) = this.shown_tab(side)
                {
                    this.activate(ix, window, cx);
                }
                this.open_palette(&OpenPalette, window, cx);
            }))
    }

    /// One side's tabs, "+" after them. Dropping a tab here moves it to this side.
    fn render_side_strip(&self, side: u8, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let shown = self.shown_tab(side);
        let tabs = self.side_strip_tabs(side, cx);
        let new_tab = Self::side_new_tab(side, cx);
        if let Some(at) = self.side_tabs(side).position(|ix| Some(ix) == shown) {
            self.reveal_side_tab(side, at);
        }
        // Tabs cut off: the buttons at both ends say so and step to them, and a list has them all,
        // as on the strip of a single pane.
        let scroll = self.strip.sides[usize::from(side.min(1))].scroll.clone();
        let edges = tabstrip::StripEdges::of(&scroll);
        div()
            .id(("dual-strip", usize::from(side)))
            .debug_selector(move || format!("dual-strip-{side}"))
            .relative()
            .h_full()
            .pl(theme::s_8())
            .pr(theme::s_8())
            .flex()
            .items_center()
            .gap(theme::s_4())
            .drag_over::<DraggedTab>(|s, _, _, _| s.bg(theme::signal_tint()))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                let from = this.tab_drag.tab.take().unwrap_or(dragged.ix);
                this.move_tab_to_side(from, side, window, cx);
            }))
            // A press on the empty strip brings its side forward.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    if this.focused_side() != side
                        && let Some(ix) = this.shown_tab(side)
                    {
                        this.activate(ix, window, cx);
                    }
                }),
            )
            .when(edges.overflow, |d| {
                d.child(Self::strip_scroll_button(
                    Some(side),
                    false,
                    edges.back,
                    cx,
                ))
            })
            // A tab or files dragged to either end scroll the tabs that way.
            .children(crate::explorer::edge_scroller(
                scroll.clone(),
                crate::explorer::ScrollAxis::Horizontal,
                cx,
            ))
            .child(
                div()
                    .id(("dual-strip-tabs", usize::from(side)))
                    .flex()
                    .items_center()
                    .gap(theme::s_4())
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    .children(tabs),
            )
            .when(edges.overflow, |d| {
                d.child(Self::strip_scroll_button(
                    Some(side),
                    true,
                    edges.forward,
                    cx,
                ))
                .child(Self::all_tabs_list(
                    Some(side),
                    tabstrip::TitleFold::KEPT,
                    cx,
                ))
            })
            .child(new_tab)
            // After the tabs, so it reads their layout of this frame.
            .child(self.side_strip_watch(side, edges))
    }
}
