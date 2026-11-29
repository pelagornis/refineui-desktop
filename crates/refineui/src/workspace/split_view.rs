//! Split View, Resize Handle and Pane Tree (brief §6 Composition).
//!
//! Built on [`crate::ResizablePanelGroup`] (percent or pixel panels, live
//! `on_resize`, the same grip [`crate::ResizableHandle`] as Resizable).
//!
//! * [`ResizeHandle`] — standalone hairline splitter
//!   ([`crate::ResizableHandleStyle::Rule`]). Used by a [`super::Dock`] edge
//!   when the shell lays the dock out itself. Visually a hairline
//!   (`borderSubtle`); the hit area is the density's `splitter_hit`
//!   (4–8px) centered on it. Hover / drag / keyboard focus thicken it to
//!   2px `borderFocus`. Column / row resize cursor (kept for the whole
//!   drag). One tab stop: ← / → (or ↑ / ↓) move it 8px, ⇧ 40px, Home /
//!   End collapse to the minimum / maximum; double-click resets to equal
//!   sizes. It starts a GPUI drag carrying [`ResizeDrag`]; the owner
//!   (Dock) turns the pointer position into sizes in `on_drag_move`.
//! * [`SplitView`] — a Resizable group. Editor panes use ratio sizing with
//!   a grip handle and a hairline stroke beside each grip (trailing on the
//!   first horizontal pane, leading on later neighbours). Dock layouts use
//!   [`SplitPaneSize::Pixels`] / [`SplitPaneSize::Flex`] with a quiet
//!   [`SplitHandleStyle::Rule`] (see [`crate::DockArea`]). Controlled
//!   (`.ratios(..)` / `.pane(..)` + `.on_resize(..)`) or uncontrolled
//!   (keyed state). Per-child minimum in px (`min_size`, default 120);
//!   dragging pushes only the two neighbours ([`resize_at`]).
//! * [`PaneTree`] — renders a whole [`PaneNode`] tree: splits become
//!   Split Views, leaves are drawn by your `render_group` closure
//!   (usually a [`super::TabGroup`]); resizes come back as
//!   `(path, ratios)` for [`super::WorkspaceLayout::set_ratios`]. With
//!   `.zoomed(group)` only that group renders.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, CursorStyle, ElementId, Entity, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, RenderOnce, Styled, Window, div, prelude::*, px,
};
use refineui_foundation::stroke;

use super::layout::{PaneNode, SplitAxis, TabGroupState, equal_ratios, resize_at};
use crate::ActiveTheme;
use crate::foundation::CursorRole;
use crate::motion::{
    LayoutProbe, TrackInteraction, child_id, focus_visible, use_focus_handle, use_interaction,
    use_layout_probe,
};
use crate::{
    ResizableHandle, ResizableHandleStyle, ResizableKeyboard, ResizableOrientation, ResizablePanel,
    ResizablePanelGroup, paint_rule_handle,
};

/// Keyboard step of a [`ResizeHandle`], px.
pub const RESIZE_STEP: f32 = 8.0;
/// ⇧ keyboard step of a [`ResizeHandle`], px.
pub const RESIZE_STEP_LARGE: f32 = 40.0;

/// Drag payload of a [`ResizeHandle`]: which owner and which boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct ResizeDrag {
    /// Owner id (the Split View / Dock that listens for it).
    pub owner: ElementId,
    /// Boundary index (between child `index` and `index + 1`).
    pub index: usize,
}

/// Invisible drag view for resize drags (the pane itself is the preview).
pub struct ResizeDragGhost;

impl Render for ResizeDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().size(px(0.))
    }
}

/// Keep the resize cursor for the whole drag (call from `on_drag_move`).
pub fn hold_resize_cursor(axis: SplitAxis, window: &mut Window, cx: &mut App) {
    let style = resize_cursor(axis);
    if cx.active_drag_cursor_style() != Some(style) {
        cx.set_active_drag_cursor_style(style, window);
    }
}

fn resize_cursor(axis: SplitAxis) -> CursorStyle {
    match axis {
        SplitAxis::Horizontal => CursorRole::ResizeColumn.style(),
        SplitAxis::Vertical => CursorRole::ResizeRow.style(),
    }
}

/// Where a [`ResizeHandle`]'s hit area sits relative to its boundary.
///
/// Alias of [`crate::ResizableHandleAlign`] so Dock and Split View share
/// the Resizable handle geometry.
pub type HandleAlign = crate::ResizableHandleAlign;

type StepHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type ResetHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A splitter. See the module docs.
#[derive(IntoElement)]
pub struct ResizeHandle {
    id: ElementId,
    axis: SplitAxis,
    drag: Option<ResizeDrag>,
    on_step: Option<StepHandler>,
    on_reset: Option<ResetHandler>,
    focusable: bool,
    align: HandleAlign,
    quiet: bool,
}

impl ResizeHandle {
    /// A handle between panes laid out along `axis` (`Horizontal` = side
    /// by side → a vertical line with a column-resize cursor).
    pub fn new(id: impl Into<ElementId>, axis: SplitAxis) -> Self {
        Self {
            id: id.into(),
            axis,
            drag: None,
            on_step: None,
            on_reset: None,
            focusable: true,
            align: HandleAlign::Center,
            quiet: false,
        }
    }

    /// Start a drag with this payload (the owner listens with
    /// `on_drag_move::<ResizeDrag>`).
    pub fn drag(mut self, drag: ResizeDrag) -> Self {
        self.drag = Some(drag);
        self
    }

    /// Keyboard nudge, px (negative = toward the start; `±INFINITY` for
    /// Home / End).
    pub fn on_step(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_step = Some(Rc::new(f));
        self
    }

    /// Double-click.
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }

    /// Hit area placement (default centered).
    pub fn align(mut self, align: HandleAlign) -> Self {
        self.align = align;
        self
    }

    /// No hairline at rest (the container already draws a border); the
    /// 2px focus line still shows on hover / drag / focus.
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// Not a tab stop (default: one tab stop).
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let hit = theme.desktop().splitter_hit.max(4.);
        let (state, i) = use_interaction(&self.id, window, cx);
        let focus = use_focus_handle(&self.id, 0, window, cx);
        let focused = self.focusable && focus.is_focused(window) && focus_visible(cx);
        let active = i.hovered || i.pressed || focused;
        let align = self.align;
        let horizontal = self.axis == SplitAxis::Horizontal;
        let axis = self.axis;
        let on_step = self.on_step.clone();
        let on_reset = self.on_reset.clone();
        let click_focus = focus.clone();

        // Paint through the shared Resizable rule handle.
        let mut el = paint_rule_handle(
            self.id.clone(),
            horizontal,
            align,
            self.quiet,
            active,
            false,
            window,
            cx,
        )
        .cursor(resize_cursor(axis))
        .track_interaction(&state);
        let shift = match align {
            HandleAlign::Center => -hit / 2.,
            HandleAlign::Start => 0.,
            HandleAlign::End => -hit,
        };
        el = if horizontal {
            el.top_0().bottom_0().w(px(hit)).ml(px(shift))
        } else {
            el.left_0().right_0().h(px(hit)).mt(px(shift))
        };
        if self.focusable {
            el = el
                .track_focus(&focus)
                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                    w.focus(&click_focus);
                    crate::root::set_focus_visible(true, w, cx);
                    cx.stop_propagation();
                    w.refresh();
                })
                .on_key_down(move |e: &KeyDownEvent, w, cx| {
                    let big = e.keystroke.modifiers.shift;
                    let step = if big { RESIZE_STEP_LARGE } else { RESIZE_STEP };
                    let (back, fwd) = if horizontal {
                        ("left", "right")
                    } else {
                        ("up", "down")
                    };
                    let k = e.keystroke.key.as_str();
                    let delta = if k == back {
                        -step
                    } else if k == fwd {
                        step
                    } else if k == "home" {
                        f32::NEG_INFINITY
                    } else if k == "end" {
                        f32::INFINITY
                    } else {
                        return;
                    };
                    cx.stop_propagation();
                    if let Some(f) = &on_step {
                        f(delta, w, cx);
                    }
                });
        }
        if let Some(drag) = self.drag {
            el = el.on_drag(drag, |_, _, _, cx| cx.new(|_| ResizeDragGhost));
        }
        el.on_click(move |e: &ClickEvent, w, cx| {
            if e.click_count() >= 2
                && let Some(f) = &on_reset
            {
                f(w, cx);
            }
        })
    }
}

type ResizeHandler = Rc<dyn Fn(&[f32], &mut Window, &mut App)>;
type PaneResetHandler = Rc<dyn Fn(usize, f32, &mut Window, &mut App)>;

/// How a [`SplitView`] pane is sized.
#[derive(Clone, Copy, Debug)]
pub enum SplitPaneSize {
    /// Fraction of the group (editor splits).
    Ratio(f32),
    /// Fixed pixel size (docks).
    Pixels {
        /// Current size, px.
        size: f32,
        /// Minimum, px.
        min: f32,
        /// Maximum, px.
        max: f32,
        /// Double-click restore size, px.
        default: Option<f32>,
    },
    /// Take leftover space after pixel panes (workspace center).
    Flex,
}

impl SplitPaneSize {
    /// Pixel dock pane.
    pub fn pixels(size: f32, min: f32, max: f32) -> Self {
        Self::Pixels {
            size,
            min,
            max,
            default: None,
        }
    }

    /// Pixel dock pane with a double-click restore size.
    pub fn pixels_with_default(size: f32, min: f32, max: f32, default: f32) -> Self {
        Self::Pixels {
            size,
            min,
            max,
            default: Some(default),
        }
    }
}

/// Visual treatment of handles between [`SplitView`] panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SplitHandleStyle {
    /// Editor grip pill + directional hairline stroke (default).
    #[default]
    Grip,
    /// Dock hairline; does not steal layout space.
    Rule {
        /// Hide the hairline at rest (container already draws a border).
        quiet: bool,
    },
}

struct SplitPane {
    child: AnyElement,
    size: SplitPaneSize,
}

/// Children along an axis with handles between them. See the module docs.
#[derive(IntoElement)]
pub struct SplitView {
    id: ElementId,
    axis: SplitAxis,
    children: Vec<AnyElement>,
    ratios: Option<Vec<f32>>,
    min_size: Vec<f32>,
    on_resize: Option<ResizeHandler>,
    panes: Vec<SplitPane>,
    handle_style: SplitHandleStyle,
    on_pane_reset: Option<PaneResetHandler>,
}

impl SplitView {
    /// An empty split.
    pub fn new(id: impl Into<ElementId>, axis: SplitAxis) -> Self {
        Self {
            id: id.into(),
            axis,
            children: Vec::new(),
            ratios: None,
            min_size: Vec::new(),
            on_resize: None,
            panes: Vec::new(),
            handle_style: SplitHandleStyle::Grip,
            on_pane_reset: None,
        }
    }

    /// Side-by-side split.
    pub fn horizontal(id: impl Into<ElementId>) -> Self {
        Self::new(id, SplitAxis::Horizontal)
    }

    /// Stacked split.
    pub fn vertical(id: impl Into<ElementId>) -> Self {
        Self::new(id, SplitAxis::Vertical)
    }

    /// Add a ratio-mode pane (editor splits).
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    /// Add ratio-mode panes.
    pub fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.children
            .extend(children.into_iter().map(|c| c.into_any_element()));
        self
    }

    /// Add a sized pane (pixel / flex / ratio). Prefer this for dock rows.
    pub fn pane(mut self, child: impl IntoElement, size: SplitPaneSize) -> Self {
        self.panes.push(SplitPane {
            child: child.into_any_element(),
            size,
        });
        self
    }

    /// Handle look between panes (default [`SplitHandleStyle::Grip`]).
    pub fn handle_style(mut self, style: SplitHandleStyle) -> Self {
        self.handle_style = style;
        self
    }

    /// Controlled sizes (fractions; normalized if they don't fit).
    pub fn ratios(mut self, ratios: Vec<f32>) -> Self {
        self.ratios = Some(ratios);
        self
    }

    /// Minimum px per pane (one value for all, or one per pane).
    pub fn min_size(mut self, min: impl Into<Vec<f32>>) -> Self {
        self.min_size = min.into();
        self
    }

    /// New sizes after a drag, keyboard step or reset.
    ///
    /// Ratio mode reports fractions summing to 1. Pixel / flex mode reports
    /// the raw panel sizes from [`crate::ResizablePanelGroup`] (px for
    /// pixel panes, leftover extent for flex).
    pub fn on_resize(mut self, f: impl Fn(&[f32], &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }

    /// Double-click on a rule / grip handle: `(pane_index, default_px)`.
    ///
    /// Only panes sized with [`SplitPaneSize::Pixels`] that set `default`
    /// fire this (Dock Area restores a dock width / height).
    pub fn on_pane_reset(
        mut self,
        f: impl Fn(usize, f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_pane_reset = Some(Rc::new(f));
        self
    }
}

/// Make `ratios` fit `n` panes (equal when they don't).
pub fn fit_ratios(ratios: Option<&[f32]>, n: usize) -> Vec<f32> {
    match ratios {
        Some(r) if r.len() == n && n > 0 && r.iter().all(|x| x.is_finite() && *x >= 0.) => {
            let sum: f32 = r.iter().sum();
            if sum <= f32::EPSILON {
                equal_ratios(n)
            } else {
                r.iter().map(|x| x / sum).collect()
            }
        }
        _ => equal_ratios(n),
    }
}

/// Move boundary `ix` by `delta_px` of `extent_px` (keyboard nudges;
/// `±INFINITY` clamps to the minimum / maximum).
pub fn nudge_ratios(
    ratios: &[f32],
    ix: usize,
    delta_px: f32,
    extent_px: f32,
    mins: &[f32],
) -> Vec<f32> {
    if ix + 1 >= ratios.len() || extent_px <= 0. {
        return ratios.to_vec();
    }
    let boundary: f32 = ratios[..=ix].iter().sum::<f32>() + delta_px / extent_px;
    let boundary = if boundary.is_finite() {
        boundary
    } else if delta_px > 0. {
        1.0
    } else {
        0.0
    };
    resize_at(ratios, ix, boundary, mins)
}

#[cfg(test)]
fn mins_frac(min_size: &[f32], n: usize, extent: f32) -> Vec<f32> {
    let extent = extent.max(1.);
    (0..n)
        .map(|i| {
            let px = match min_size.len() {
                0 => 120.,
                1 => min_size[0],
                _ => min_size.get(i).copied().unwrap_or(0.),
            };
            // Never let the minimums exceed the space.
            (px / extent).min(1. / n as f32)
        })
        .collect()
}

fn extent_of(p: &LayoutProbe, axis: SplitAxis) -> f32 {
    p.container
        .map(|b| match axis {
            SplitAxis::Horizontal => f32::from(b.size.width),
            SplitAxis::Vertical => f32::from(b.size.height),
        })
        .unwrap_or(0.)
}

impl RenderOnce for SplitView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.panes.is_empty() {
            return self.render_panes(window, cx);
        }
        self.render_ratios(window, cx)
    }
}

impl SplitView {
    fn base_group(&self, horizontal: bool) -> ResizablePanelGroup {
        ResizablePanelGroup::new(self.id.clone())
            .orientation(if horizontal {
                ResizableOrientation::Horizontal
            } else {
                ResizableOrientation::Vertical
            })
            .keyboard(ResizableKeyboard::Pixels {
                step: RESIZE_STEP,
                large: RESIZE_STEP_LARGE,
            })
    }

    fn render_ratios(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let n = self.children.len();
        let own: Entity<Option<Vec<f32>>> =
            window.use_keyed_state(child_id(&self.id, "ratios"), cx, |_, _| None);
        let ratios = match &self.ratios {
            Some(r) => fit_ratios(Some(r), n),
            None => fit_ratios(own.read(cx).as_deref(), n),
        };
        let measure = use_layout_probe(&self.id, window, cx);
        let axis = self.axis;
        let horizontal = axis == SplitAxis::Horizontal;
        let mut group = self.base_group(horizontal);
        let min_size = Rc::new(self.min_size);
        let apply: ResizeHandler = {
            let user = self.on_resize.clone();
            let own = own.clone();
            Rc::new(move |r: &[f32], w: &mut Window, cx: &mut App| {
                own.update(cx, |s, cx| {
                    *s = Some(r.to_vec());
                    cx.notify();
                });
                if let Some(f) = &user {
                    f(r, w, cx);
                }
            })
        };

        let n_u = n;
        let hair = px(stroke::HAIRLINE);
        let rule = cx.theme().colors.border_subtle;
        let to_ratios = {
            let apply = apply.clone();
            Rc::new(move |sizes: &[f32], w: &mut Window, cx: &mut App| {
                let sum: f32 = sizes.iter().copied().sum::<f32>().max(f32::EPSILON);
                let next: Vec<f32> = sizes.iter().map(|x| x / sum).collect();
                apply(&next, w, cx);
            }) as ResizeHandler
        };
        let a = to_ratios.clone();
        let b = to_ratios;
        group = group
            .on_resize(move |s, w, cx| a(s, w, cx))
            .on_layout(move |s, w, cx| b(s, w, cx));
        let extent = extent_of(measure.read(cx), axis);
        for (i, (child, r)) in self.children.into_iter().zip(ratios.iter()).enumerate() {
            let specified = match min_size.len() {
                0 => 120.,
                1 => min_size[0],
                _ => min_size.get(i).copied().unwrap_or(0.),
            };
            let min_px = if extent > 0. {
                specified.min(extent / n_u.max(1) as f32)
            } else {
                specified
            };
            let has_grip_after = i + 1 < n_u;
            let stroke_trailing = has_grip_after && i == 0 && horizontal;
            let stroke_leading = i > 0 && !(horizontal && i == 1);
            let content = split_pane_with_stroke(
                child,
                horizontal,
                stroke_leading,
                stroke_trailing,
                hair,
                rule,
            );
            group = group.panel(
                ResizablePanel::new()
                    .size(*r * 100.)
                    .min_size(0.)
                    .min_px(min_px)
                    .child(content),
            );
            if has_grip_after {
                let reset = apply.clone();
                let mut h = ResizableHandle::new().with_handle(true);
                h = h.on_reset(move |w, cx| reset(&equal_ratios(n_u), w, cx));
                group = group.handle(h);
            }
        }
        group.into_any_element()
    }

    fn render_panes(self, _window: &mut Window, _cx: &mut App) -> AnyElement {
        let horizontal = self.axis == SplitAxis::Horizontal;
        let n = self.panes.len();
        let user = self.on_resize.clone();
        let pane_reset = self.on_pane_reset.clone();
        let handle_style = self.handle_style;
        let mut group = self.base_group(horizontal);
        if let Some(f) = user {
            let a = f.clone();
            let b = f;
            group = group
                .on_resize(move |s, w, cx| a(s, w, cx))
                .on_layout(move |s, w, cx| b(s, w, cx));
        }

        let defaults: Vec<Option<f32>> = self
            .panes
            .iter()
            .map(|p| match p.size {
                SplitPaneSize::Pixels { default, .. } => default,
                _ => None,
            })
            .collect();

        let hair = px(stroke::HAIRLINE);
        let rule = _cx.theme().colors.border_subtle;
        for (i, pane) in self.panes.into_iter().enumerate() {
            let has_grip_after = i + 1 < n;
            let content = match handle_style {
                SplitHandleStyle::Grip => {
                    let stroke_trailing = has_grip_after && i == 0 && horizontal;
                    let stroke_leading = i > 0 && !(horizontal && i == 1);
                    split_pane_with_stroke(
                        pane.child,
                        horizontal,
                        stroke_leading,
                        stroke_trailing,
                        hair,
                        rule,
                    )
                }
                SplitHandleStyle::Rule { .. } => pane.child,
            };
            let panel = match pane.size {
                SplitPaneSize::Flex => ResizablePanel::new().flex().child(content),
                SplitPaneSize::Ratio(r) => ResizablePanel::new()
                    .size(r * 100.)
                    .min_size(0.)
                    .child(content),
                SplitPaneSize::Pixels {
                    size,
                    min,
                    max,
                    default: _,
                } => ResizablePanel::new()
                    .size_px(size)
                    .min_px(min)
                    .max_px(max)
                    .child(content),
            };
            group = group.panel(panel);
            if i + 1 >= n {
                continue;
            }
            // Reset the pixel dock adjacent to this handle: the leading pane
            // when it is a dock (left), otherwise the trailing pane (right /
            // bottom).
            let reset = defaults[i]
                .map(|d| (i, d))
                .or_else(|| defaults.get(i + 1).copied().flatten().map(|d| (i + 1, d)));
            let mut h = match handle_style {
                SplitHandleStyle::Grip => ResizableHandle::new().with_handle(true),
                SplitHandleStyle::Rule { quiet } => ResizableHandle::new()
                    .style(ResizableHandleStyle::Rule)
                    .quiet(quiet),
            };
            if let (Some((ix, default)), Some(cb)) = (reset, pane_reset.clone()) {
                h = h.on_reset(move |w, cx| cb(ix, default, w, cx));
            }
            group = group.handle(h);
        }
        group.into_any_element()
    }
}

/// Wrap a split pane with an optional leading / trailing hairline.
fn split_pane_with_stroke(
    child: AnyElement,
    horizontal: bool,
    leading: bool,
    trailing: bool,
    hair: gpui::Pixels,
    rule: gpui::Hsla,
) -> AnyElement {
    if !leading && !trailing {
        return child;
    }
    let line = || div().flex_none().bg(rule);
    if horizontal {
        div()
            .size_full()
            .flex()
            .flex_row()
            .min_w_0()
            .when(leading, |d| d.child(line().w(hair).h_full()))
            .child(div().flex_1().min_w_0().h_full().child(child))
            .when(trailing, |d| d.child(line().w(hair).h_full()))
            .into_any_element()
    } else {
        div()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .when(leading, |d| d.child(line().h(hair).w_full()))
            .child(div().flex_1().min_h_0().w_full().child(child))
            .when(trailing, |d| d.child(line().h(hair).w_full()))
            .into_any_element()
    }
}

type GroupRenderer = Rc<dyn Fn(&TabGroupState, &mut Window, &mut App) -> AnyElement>;
type PathResize = Rc<dyn Fn(&[usize], &[f32], &mut Window, &mut App)>;

/// Renders a [`PaneNode`] tree. See the module docs.
#[derive(IntoElement)]
pub struct PaneTree {
    id: ElementId,
    node: PaneNode,
    render_group: GroupRenderer,
    on_resize: Option<PathResize>,
    zoomed: Option<String>,
    min_size: f32,
}

impl PaneTree {
    /// Render `node`, drawing each tab group with `render_group`.
    pub fn new(
        id: impl Into<ElementId>,
        node: &PaneNode,
        render_group: impl Fn(&TabGroupState, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            node: node.clone(),
            render_group: Rc::new(render_group),
            on_resize: None,
            zoomed: None,
            min_size: 160.,
        }
    }

    /// A split's ratios changed: `(path to the split, ratios)`.
    pub fn on_resize(
        mut self,
        f: impl Fn(&[usize], &[f32], &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }

    /// Show only this group (zoom).
    pub fn zoomed(mut self, group: Option<String>) -> Self {
        self.zoomed = group;
        self
    }

    /// Minimum pane size, px (default 160).
    pub fn min_size(mut self, px: f32) -> Self {
        self.min_size = px;
        self
    }
}

fn find_group<'a>(node: &'a PaneNode, id: &str) -> Option<&'a TabGroupState> {
    match node {
        PaneNode::Tabs(g) => (g.id == id).then_some(g),
        PaneNode::Split { children, .. } => children.iter().find_map(|c| find_group(c, id)),
    }
}

fn split_id(root: &ElementId, path: &[usize]) -> ElementId {
    let key = path
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(".");
    ElementId::Name(format!("{root}/split:{key}").into())
}

impl PaneTree {
    fn node_el(
        &self,
        node: &PaneNode,
        path: &mut Vec<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match node {
            PaneNode::Tabs(g) => (self.render_group)(g, window, cx),
            PaneNode::Split {
                axis,
                children,
                ratios,
            } => {
                let mut split = SplitView::new(split_id(&self.id, path), *axis)
                    .ratios(ratios.clone())
                    .min_size(vec![self.min_size]);
                if let Some(f) = self.on_resize.clone() {
                    let at = path.clone();
                    split = split.on_resize(move |r, w, cx| f(&at, r, w, cx));
                }
                for (i, c) in children.iter().enumerate() {
                    path.push(i);
                    let el = self.node_el(c, path, window, cx);
                    path.pop();
                    split = split.child(el);
                }
                split.into_any_element()
            }
        }
    }
}

impl RenderOnce for PaneTree {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let zoomed = self
            .zoomed
            .as_deref()
            .and_then(|z| find_group(&self.node, z))
            .cloned();
        let body = match zoomed {
            Some(g) => (self.render_group)(&g, window, cx),
            None => {
                let node = self.node.clone();
                self.node_el(&node, &mut Vec::new(), window, cx)
            }
        };
        div().id(self.id.clone()).size_full().child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratios_fit_and_nudge() {
        assert_eq!(fit_ratios(None, 2), vec![0.5, 0.5]);
        assert_eq!(fit_ratios(Some(&[1.0, 3.0]), 2), vec![0.25, 0.75]);
        assert_eq!(fit_ratios(Some(&[0.5]), 2), vec![0.5, 0.5]);
        assert_eq!(fit_ratios(Some(&[f32::NAN, 1.0]), 2), vec![0.5, 0.5]);
        // 1000px wide, 8px step → 0.8%.
        let r = nudge_ratios(&[0.5, 0.5], 0, 8.0, 1000.0, &[0.1, 0.1]);
        assert!((r[0] - 0.508).abs() < 1e-5 && (r[1] - 0.492).abs() < 1e-5);
        // Home / End clamp to the minimums.
        let r = nudge_ratios(&[0.5, 0.5], 0, f32::NEG_INFINITY, 1000.0, &[0.1, 0.1]);
        assert!((r[0] - 0.1).abs() < 1e-5);
        let r = nudge_ratios(&[0.5, 0.5], 0, f32::INFINITY, 1000.0, &[0.1, 0.1]);
        assert!((r[1] - 0.1).abs() < 1e-5);
        // Out-of-range boundary is a no-op.
        assert_eq!(nudge_ratios(&[1.0], 0, 8.0, 100.0, &[0.1]), vec![1.0]);
        // Minimums never exceed an equal share.
        let m = mins_frac(&[500.0], 3, 900.0);
        assert!(m.iter().all(|x| (*x - 1.0 / 3.0).abs() < 1e-6));
        assert_eq!(mins_frac(&[], 2, 1200.0), vec![0.1, 0.1]);
    }

    #[test]
    fn split_ids_are_unique_per_path() {
        let root: ElementId = "tree".into();
        assert_ne!(split_id(&root, &[0]), split_id(&root, &[0, 0]));
        assert_ne!(split_id(&root, &[1]), split_id(&root, &[]));
    }
}
