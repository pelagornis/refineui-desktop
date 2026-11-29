//! Resizable — web `ResizablePanelGroup` / `ResizablePanel` / `ResizableHandle`.
//!
//! Panels are flex items whose `flex-grow` is their size percentage
//! (`flex-basis: 0`, `min-width: minSize%`), separated by 12px handles
//! (`foundation-size-120`). Dragging a handle moves the boundary between
//! its two neighbours, clamped by both panels' min / max:
//! `minLeft = max(left.min, pair − right.max)`,
//! `maxLeft = min(left.max, pair − right.min)`.
//! `withHandle` draws only a centered 4×32 pill (`borderDefault`, hover /
//! focus / drag `borderStrong`, `duration-fast`); there is no full-length
//! rule. Split View paints its own hairline beside / below the grip.
//! Keyboard: arrows move 2% (Shift 10%), Home / End jump to min / max.
//!
//! Workspace callers ([`crate::SplitView`], including [`crate::DockArea`]
//! which builds on it) can also size panels in pixels or as flex leftovers,
//! use a hairline "rule" handle that does not steal layout space, fire live
//! `on_resize` callbacks, and reset a boundary on double-click. Rule handles
//! are painted last as overlays on the group (the same stacking as a
//! standalone [`crate::ResizeHandle`]) so a neighbouring pane cannot cover
//! the hairline, the hover / drag highlight, or the hit area.

use std::rc::Rc;

use gpui::{
    AnyElement, App, CursorStyle, ElementId, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, RenderOnce, Styled, Window,
    div, prelude::*, px, relative,
};
use refineui_foundation::stroke;

use crate::ActiveTheme;
use crate::motion::{
    Motion, TrackInteraction, animate, child_id, focus_visible, probe, use_focus_handle,
    use_interaction, use_layout_probe,
};

/// Web `KEYBOARD_STEP`.
const KEYBOARD_STEP: f32 = 2.;
/// Web `KEYBOARD_STEP_LARGE`.
const KEYBOARD_STEP_LARGE: f32 = 10.;
/// Handle hit area (`foundation-size-120`).
const HANDLE: f32 = 12.;
/// Grip pill (`foundation-size-40` × `foundation-size-320`).
const GRIP_THICKNESS: f32 = 4.;
const GRIP_LENGTH: f32 = 32.;

/// Group direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResizableOrientation {
    /// Panels side by side (vertical handles, `col-resize`).
    #[default]
    Horizontal,
    /// Panels stacked (horizontal handles, `row-resize`).
    Vertical,
}

/// How keyboard nudges are measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResizableKeyboard {
    /// Percent of the group (web: 2 / 10).
    Percent {
        /// Arrow key step.
        step: f32,
        /// Shift + arrow step.
        large: f32,
    },
    /// Pixels (workspace Split View: 8 / 40).
    Pixels {
        /// Arrow key step.
        step: f32,
        /// Shift + arrow step.
        large: f32,
    },
}

impl Default for ResizableKeyboard {
    fn default() -> Self {
        Self::Percent {
            step: KEYBOARD_STEP,
            large: KEYBOARD_STEP_LARGE,
        }
    }
}

/// How a panel is sized inside the group.
#[derive(Clone, Copy, Debug)]
enum PanelSizing {
    /// Percentage of the group (web default).
    Percent,
    /// Fixed width / height in pixels (docks).
    Pixels,
    /// Takes leftover space after pixel panels.
    Flex,
}

/// One panel in a [`ResizablePanelGroup`].
pub struct ResizablePanel {
    default_size: f32,
    min_size: f32,
    max_size: f32,
    size: Option<f32>,
    sizing: PanelSizing,
    size_px: Option<f32>,
    min_px: Option<f32>,
    max_px: Option<f32>,
    children: Vec<AnyElement>,
}

impl Default for ResizablePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl ResizablePanel {
    /// New panel: `defaultSize` 50, `minSize` 10, `maxSize` 100.
    pub fn new() -> Self {
        Self {
            default_size: 50.,
            min_size: 10.,
            max_size: 100.,
            size: None,
            sizing: PanelSizing::Percent,
            size_px: None,
            min_px: None,
            max_px: None,
            children: Vec::new(),
        }
    }

    /// Initial size (% of the group).
    pub fn default_size(mut self, pct: f32) -> Self {
        self.default_size = pct;
        self
    }

    /// Minimum size (%).
    pub fn min_size(mut self, pct: f32) -> Self {
        self.min_size = pct;
        self
    }

    /// Maximum size (%).
    pub fn max_size(mut self, pct: f32) -> Self {
        self.max_size = pct;
        self
    }

    /// Controlled size (%). Applied whenever the value changes (drags in
    /// between move freely; report them back through `on_layout`).
    pub fn size(mut self, pct: f32) -> Self {
        self.size = Some(pct);
        self.sizing = PanelSizing::Percent;
        self
    }

    /// Minimum size in pixels (converted to a percent once the group is
    /// measured; used by Split View).
    pub fn min_px(mut self, px: f32) -> Self {
        self.min_px = Some(px);
        self
    }

    /// Maximum size in pixels.
    pub fn max_px(mut self, px: f32) -> Self {
        self.max_px = Some(px);
        self
    }

    /// Controlled size in pixels (a dock). The panel no longer shares a
    /// percentage of the group; leftover space goes to [`Self::flex`] panels.
    pub fn size_px(mut self, px: f32) -> Self {
        self.size_px = Some(px);
        self.sizing = PanelSizing::Pixels;
        self
    }

    /// Take leftover space after pixel-sized panels (the workspace center).
    pub fn flex(mut self) -> Self {
        self.sizing = PanelSizing::Flex;
        self
    }

    /// Panel content.
    pub fn child(mut self, el: impl IntoElement) -> Self {
        self.children.push(el.into_any_element());
        self
    }
}

/// Visual treatment of a [`ResizableHandle`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResizableHandleStyle {
    /// Web: 12px hit area, optional 4×32 grip pill.
    #[default]
    Grip,
    /// Workspace: a hairline that thickens on hover, overlaid so it does
    /// not steal space from the panels.
    Rule,
}

/// Where a rule handle's hit area sits relative to the boundary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResizableHandleAlign {
    /// Centered on the boundary (between two panes).
    #[default]
    Center,
    /// After the boundary (line at the start) — e.g. a right dock's edge.
    Start,
    /// Before the boundary (line at the end) — e.g. a left dock's edge.
    End,
}

type ResetHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Separator between two panels.
#[derive(Clone, Default)]
pub struct ResizableHandle {
    with_handle: bool,
    disabled: bool,
    style: ResizableHandleStyle,
    quiet: bool,
    align: ResizableHandleAlign,
    on_reset: Option<ResetHandler>,
}

impl ResizableHandle {
    /// Invisible hit area.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draw the center pill (Grip style).
    pub fn with_handle(mut self, on: bool) -> Self {
        self.with_handle = on;
        self
    }

    /// Disable dragging (`opacity: 0.5`, no pointer).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Hairline rule (workspace) or web grip (default).
    pub fn style(mut self, style: ResizableHandleStyle) -> Self {
        self.style = style;
        self
    }

    /// No hairline at rest (the container already draws a border).
    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// Hit area placement for [`ResizableHandleStyle::Rule`].
    pub fn align(mut self, align: ResizableHandleAlign) -> Self {
        self.align = align;
        self
    }

    /// Double-click (Split View equal-reset, Dock default size).
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }
}

enum Item {
    Panel(ResizablePanel),
    Handle(ResizableHandle),
}

#[derive(Default)]
struct GroupState {
    /// Size per panel: percentages in percent-mode, pixels for `Pixels`
    /// panels in mixed mode (flex panels ignore their slot).
    sizes: Vec<f32>,
    /// Active drag: (handle index, pointer start, left size at start, right size at start).
    drag: Option<(usize, Pixels, f32, f32)>,
    /// Controlled sizes applied last frame — a controlled value is applied
    /// only when it changes, so dragging between `on_layout` updates works.
    applied: Vec<Option<f32>>,
}

type LayoutHandler = Rc<dyn Fn(&[f32], &mut Window, &mut App)>;

/// Panel group (web `ResizablePanelGroup`).
#[derive(IntoElement)]
pub struct ResizablePanelGroup {
    id: ElementId,
    orientation: ResizableOrientation,
    items: Vec<Item>,
    on_layout: Option<LayoutHandler>,
    on_resize: Option<LayoutHandler>,
    keyboard: ResizableKeyboard,
}

impl ResizablePanelGroup {
    /// New horizontal group.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            orientation: ResizableOrientation::Horizontal,
            items: Vec::new(),
            on_layout: None,
            on_resize: None,
            keyboard: ResizableKeyboard::default(),
        }
    }

    /// Direction.
    pub fn orientation(mut self, o: ResizableOrientation) -> Self {
        self.orientation = o;
        self
    }

    /// Stack panels vertically.
    pub fn vertical(self) -> Self {
        self.orientation(ResizableOrientation::Vertical)
    }

    /// Append a panel.
    pub fn panel(mut self, p: ResizablePanel) -> Self {
        self.items.push(Item::Panel(p));
        self
    }

    /// Append a handle (between two panels).
    pub fn handle(mut self, h: ResizableHandle) -> Self {
        self.items.push(Item::Handle(h));
        self
    }

    /// Called after a drag / key resize settles with every panel's size
    /// (% in a percent group, px for pixel panels and 0 for flex panels
    /// in a mixed group).
    pub fn on_layout(mut self, f: impl Fn(&[f32], &mut Window, &mut App) + 'static) -> Self {
        self.on_layout = Some(Rc::new(f));
        self
    }

    /// Called on every drag move (and on keyboard) with the same payload
    /// as [`Self::on_layout`]. Workspace layouts use this to persist live
    /// ratios.
    pub fn on_resize(mut self, f: impl Fn(&[f32], &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }

    /// Keyboard nudge unit (default: 2% / 10%).
    pub fn keyboard(mut self, k: ResizableKeyboard) -> Self {
        self.keyboard = k;
        self
    }
}

#[derive(Clone, Copy)]
struct Limits {
    min: f32,
    max: f32,
}

/// Web `resizeBetween`: move `delta` % from right to left within both limits.
fn resize_between(sizes: &mut [f32], limits: &[Limits], left: usize, delta_from: f32, delta: f32) {
    let right = left + 1;
    if right >= sizes.len() {
        return;
    }
    let pair = sizes[left] + sizes[right];
    let min_left = limits[left].min.max(pair - limits[right].max);
    let max_left = limits[left].max.min(pair - limits[right].min);
    let next = (delta_from + delta).clamp(min_left, max_left.max(min_left));
    sizes[left] = next;
    sizes[right] = pair - next;
}

fn resize_px(
    sizes: &mut [f32],
    kinds: &[PanelSizing],
    limits: &[Limits],
    left: usize,
    left_from: f32,
    right_from: f32,
    delta: f32,
) {
    let right = left + 1;
    if right >= sizes.len() {
        return;
    }
    let clamp = |ix: usize, v: f32| v.clamp(limits[ix].min, limits[ix].max.max(limits[ix].min));
    match (kinds[left], kinds[right]) {
        (PanelSizing::Pixels, PanelSizing::Pixels) => {
            let pair = sizes[left] + sizes[right];
            let next = clamp(left, left_from + delta);
            let next = next.min(pair - limits[right].min).max(limits[left].min);
            sizes[left] = next;
            sizes[right] = pair - next;
        }
        (PanelSizing::Pixels, _) => sizes[left] = clamp(left, left_from + delta),
        (_, PanelSizing::Pixels) => {
            // `right_from` is the trailing pixel pane's size at drag start;
            // using the current size here would compound `delta` every move.
            sizes[right] = clamp(right, right_from - delta);
        }
        _ => resize_between(sizes, limits, left, left_from, delta),
    }
}

/// Laid-out length of each panel along the group axis, in px.
fn panel_lengths(sizes: &[f32], kinds: &[PanelSizing], avail: f32) -> Vec<f32> {
    let flex_n = kinds
        .iter()
        .filter(|k| matches!(k, PanelSizing::Flex))
        .count() as f32;
    let used: f32 = sizes
        .iter()
        .zip(kinds)
        .map(|(s, k)| match k {
            PanelSizing::Pixels => *s,
            PanelSizing::Percent => *s / 100. * avail,
            PanelSizing::Flex => 0.,
        })
        .sum();
    let leftover = (avail - used).max(0.);
    sizes
        .iter()
        .zip(kinds)
        .map(|(s, k)| match k {
            PanelSizing::Pixels => s.max(0.),
            PanelSizing::Percent => (*s / 100. * avail).max(0.),
            PanelSizing::Flex => {
                if flex_n > 0. {
                    leftover / flex_n
                } else {
                    0.
                }
            }
        })
        .collect()
}

/// Where a rule handle is anchored on the group (the handle itself is then
/// absolutely placed around that boundary, like pre-rebuild [`crate::ResizeHandle`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum RuleOffset {
    /// Pixels from the start of the group.
    Start(f32),
    /// Pixels from the end of the group.
    End(f32),
    /// Fraction of the group (percent layouts; no extent needed).
    Frac(f32),
}

/// Offset of the boundary after `consumed` px / `consumed_pct` percent.
/// Prefers an end-anchored offset when a flex panel is behind the handle so
/// a missing extent still places a right / bottom dock correctly.
fn rule_offset(
    mixed: bool,
    consumed: f32,
    consumed_pct: f32,
    total: f32,
    kinds: &[PanelSizing],
    next_panel: usize,
) -> RuleOffset {
    if !mixed {
        return RuleOffset::Frac(consumed_pct / 100.);
    }
    let rest = (total - consumed).max(0.);
    let flex_before = kinds[..next_panel]
        .iter()
        .any(|k| matches!(k, PanelSizing::Flex));
    let flex_after = kinds
        .get(next_panel..)
        .into_iter()
        .flatten()
        .any(|k| matches!(k, PanelSizing::Flex));
    if !flex_before {
        RuleOffset::Start(consumed)
    } else if !flex_after {
        RuleOffset::End(rest)
    } else {
        RuleOffset::Start(consumed)
    }
}

fn rule_anchor(horizontal: bool, offset: RuleOffset) -> gpui::Div {
    let d = div()
        .absolute()
        .when(horizontal, |d| d.top_0().bottom_0().w(px(0.)))
        .when(!horizontal, |d| d.left_0().right_0().h(px(0.)));
    match offset {
        RuleOffset::Start(v) if horizontal => d.left(px(v)),
        RuleOffset::Start(v) => d.top(px(v)),
        RuleOffset::End(v) if horizontal => d.right(px(v)),
        RuleOffset::End(v) => d.bottom(px(v)),
        RuleOffset::Frac(f) if horizontal => d.left(relative(f)),
        RuleOffset::Frac(f) => d.top(relative(f)),
    }
}

impl RenderOnce for ResizablePanelGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.theme().colors;
        let horizontal = self.orientation == ResizableOrientation::Horizontal;
        let kinds: Vec<PanelSizing> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Panel(p) => Some(p.sizing),
                Item::Handle(_) => None,
            })
            .collect();
        let mixed = kinds
            .iter()
            .any(|k| matches!(k, PanelSizing::Pixels | PanelSizing::Flex));
        let defaults: Vec<f32> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Panel(p) => Some(match p.sizing {
                    PanelSizing::Pixels => p.size_px.unwrap_or(p.default_size),
                    _ => p.default_size,
                }),
                Item::Handle(_) => None,
            })
            .collect();
        let state = window.use_keyed_state(child_id(&self.id, "resizable"), cx, |_, _| {
            GroupState::default()
        });
        if state.read(cx).sizes.len() != defaults.len() {
            let norm = if mixed {
                defaults.clone()
            } else {
                let sum: f32 = defaults.iter().sum::<f32>().max(f32::EPSILON);
                defaults.iter().map(|d| d / sum * 100.).collect()
            };
            state.update(cx, |s, _| s.sizes = norm);
        }
        // Controlled sizes win.
        let mut panel_ix = 0;
        let mut controlled = Vec::new();
        for it in &self.items {
            if let Item::Panel(p) = it {
                let value = match p.sizing {
                    PanelSizing::Pixels => p.size_px,
                    _ => p.size,
                };
                controlled.push((panel_ix, value));
                panel_ix += 1;
            }
        }
        state.update(cx, |s, _| {
            if s.applied.len() != controlled.len() {
                s.applied = vec![None; controlled.len()];
            }
            for (ix, size) in &controlled {
                if let Some(size) = size
                    && s.applied[*ix] != Some(*size)
                {
                    s.sizes[*ix] = *size;
                    s.applied[*ix] = Some(*size);
                }
            }
        });

        let group_probe = use_layout_probe(&self.id, window, cx);
        let extent = group_probe.read(cx).container.map(|b| {
            if horizontal {
                f32::from(b.size.width)
            } else {
                f32::from(b.size.height)
            }
        });
        let grip_count = self
            .items
            .iter()
            .filter(|i| matches!(i, Item::Handle(h) if h.style == ResizableHandleStyle::Grip))
            .count();
        let avail = extent
            .map(|e| (e - HANDLE * grip_count as f32).max(1.))
            .unwrap_or(1.);

        let limits: Vec<Limits> = self
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Panel(p) => {
                    let (mut min, mut max) = if mixed {
                        (p.min_px.unwrap_or(0.), p.max_px.unwrap_or(f32::INFINITY))
                    } else {
                        (p.min_size, p.max_size)
                    };
                    if !mixed {
                        if let (Some(px), Some(_)) = (p.min_px, extent) {
                            min = min.max(px / avail * 100.);
                        }
                        if let (Some(px), Some(_)) = (p.max_px, extent) {
                            max = max.min(px / avail * 100.);
                        }
                    }
                    Some(Limits { min, max })
                }
                Item::Handle(_) => None,
            })
            .collect();
        let sizes = state.read(cx).sizes.clone();
        let dragging = state.read(cx).drag;
        let limits = Rc::new(limits);
        let kinds = Rc::new(kinds);

        let lengths = panel_lengths(&sizes, &kinds, avail);
        let total = extent
            .unwrap_or_else(|| lengths.iter().copied().sum::<f32>() + HANDLE * grip_count as f32);
        let hit = cx.theme().desktop().splitter_hit.max(4.);
        let mut children: Vec<AnyElement> = Vec::new();
        let mut rule_overlays: Vec<(RuleOffset, AnyElement)> = Vec::new();
        let mut panel_ix = 0usize;
        let mut consumed = 0.0f32;
        let mut consumed_pct = 0.0f32;
        for item in self.items {
            match item {
                Item::Panel(p) => {
                    let grow = sizes.get(panel_ix).copied().unwrap_or(p.default_size);
                    let mut d = div()
                        .relative()
                        .flex()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden();
                    d = match p.sizing {
                        PanelSizing::Pixels => {
                            let w = px(grow.max(0.));
                            d.flex_none()
                                .when(horizontal, |d| d.w(w))
                                .when(!horizontal, |d| d.h(w))
                        }
                        PanelSizing::Flex => d.flex_1().flex_basis(px(0.)).flex_shrink(),
                        PanelSizing::Percent => {
                            d = d.flex_basis(px(0.)).flex_shrink();
                            d.style().flex_grow = Some(grow.max(0.));
                            if horizontal {
                                d.h_full().min_w(relative(p.min_size / 100.))
                            } else {
                                d.w_full().min_h(relative(p.min_size / 100.))
                            }
                        }
                    };
                    if !matches!(p.sizing, PanelSizing::Percent) {
                        d = if horizontal { d.h_full() } else { d.w_full() };
                    }
                    children.push(d.children(p.children).into_any_element());
                    consumed += lengths.get(panel_ix).copied().unwrap_or(0.);
                    if matches!(p.sizing, PanelSizing::Percent) {
                        consumed_pct += sizes.get(panel_ix).copied().unwrap_or(0.);
                    }
                    panel_ix += 1;
                }
                Item::Handle(h) => {
                    let left = panel_ix.saturating_sub(1);
                    let hid = ElementId::NamedChild(
                        Box::new(self.id.clone()),
                        format!("handle-{left}").into(),
                    );
                    let (istate, i) = use_interaction(&hid, window, cx);
                    let focus = use_focus_handle(&hid, 0, window, cx);
                    let active = dragging.is_some_and(|(ix, _, _, _)| ix == left);
                    let focused = focus.is_focused(window) && focus_visible(cx);
                    let lit = !h.disabled && (i.hovered || active || focused);
                    let down_state = state.clone();
                    let click_focus = focus.clone();
                    let key_state = state.clone();
                    let key_limits = limits.clone();
                    let key_kinds = kinds.clone();
                    let key_kb = self.keyboard;
                    let mixed_keys = mixed;
                    let report = {
                        let layout = self.on_layout.clone();
                        let resize = self.on_resize.clone();
                        move |sizes: &[f32], w: &mut Window, cx: &mut App| {
                            if let Some(f) = &resize {
                                f(sizes, w, cx);
                            }
                            if let Some(f) = &layout {
                                // Keyboard is a settled change.
                                f(sizes, w, cx);
                            }
                        }
                    };
                    let is_rule = h.style == ResizableHandleStyle::Rule;
                    let mut el = if is_rule {
                        paint_rule_handle(
                            hid, horizontal, h.align, h.quiet, lit, h.disabled, window, cx,
                        )
                    } else {
                        grip_handle_div(
                            hid,
                            horizontal,
                            h.with_handle,
                            h.disabled,
                            lit,
                            c,
                            window,
                            cx,
                        )
                    };
                    if is_rule {
                        let shift = match h.align {
                            ResizableHandleAlign::Center => -hit / 2.,
                            ResizableHandleAlign::Start => 0.,
                            ResizableHandleAlign::End => -hit,
                        };
                        el = if horizontal {
                            el.top_0().bottom_0().w(px(hit)).ml(px(shift))
                        } else {
                            el.left_0().right_0().h(px(hit)).mt(px(shift))
                        };
                    }
                    if !h.disabled {
                        el = el
                            .cursor(if horizontal {
                                CursorStyle::ResizeLeftRight
                            } else {
                                CursorStyle::ResizeUpDown
                            })
                            .track_focus(&focus)
                            .track_interaction(&istate)
                            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, cx| {
                                w.focus(&click_focus);
                                crate::root::set_focus_visible(true, w, cx);
                                let pos = if horizontal {
                                    e.position.x
                                } else {
                                    e.position.y
                                };
                                down_state.update(cx, |s, _| {
                                    let left_from = s.sizes.get(left).copied().unwrap_or(0.);
                                    let right_from = s.sizes.get(left + 1).copied().unwrap_or(0.);
                                    s.drag = Some((left, pos, left_from, right_from));
                                });
                                cx.stop_propagation();
                                w.refresh();
                            })
                            .on_key_down(move |e: &KeyDownEvent, w, cx| {
                                let shift = e.keystroke.modifiers.shift;
                                let (step, large, in_px) = match key_kb {
                                    ResizableKeyboard::Percent { step, large } => {
                                        (step, large, false)
                                    }
                                    ResizableKeyboard::Pixels { step, large } => {
                                        (step, large, true)
                                    }
                                };
                                let step = if shift { large } else { step };
                                let key = e.keystroke.key.as_str();
                                let delta = match (key, horizontal) {
                                    ("left", true) | ("up", false) => Some(-step),
                                    ("right", true) | ("down", false) => Some(step),
                                    ("home", _) => Some(f32::NEG_INFINITY),
                                    ("end", _) => Some(f32::INFINITY),
                                    _ => None,
                                };
                                let Some(delta) = delta else { return };
                                cx.stop_propagation();
                                let sizes = key_state.update(cx, |s, _| {
                                    let left_from = s.sizes.get(left).copied().unwrap_or(0.);
                                    let right_from = s.sizes.get(left + 1).copied().unwrap_or(0.);
                                    let mut delta = if delta.is_finite() {
                                        delta
                                    } else {
                                        delta.signum() * 10_000.
                                    };
                                    if in_px && !mixed_keys {
                                        delta = delta / avail * 100.;
                                    }
                                    if mixed_keys {
                                        resize_px(
                                            &mut s.sizes,
                                            &key_kinds,
                                            &key_limits,
                                            left,
                                            left_from,
                                            right_from,
                                            delta,
                                        );
                                    } else {
                                        resize_between(
                                            &mut s.sizes,
                                            &key_limits,
                                            left,
                                            left_from,
                                            delta,
                                        );
                                    }
                                    s.sizes.clone()
                                });
                                report(&sizes, w, cx);
                                w.refresh();
                            });
                        if let Some(reset) = h.on_reset.clone() {
                            el = el.on_click(move |e, w, cx| {
                                if e.click_count() >= 2 {
                                    reset(w, cx);
                                }
                            });
                        }
                    }
                    if is_rule {
                        let offset =
                            rule_offset(mixed, consumed, consumed_pct, total, &kinds, panel_ix);
                        rule_overlays.push((offset, el.into_any_element()));
                    } else {
                        consumed += HANDLE;
                        children.push(el.into_any_element());
                    }
                }
            }
        }
        // Paint rule handles after every pane so a pane fill cannot cover
        // the hairline, the hover highlight, or the hit area.
        for (offset, el) in rule_overlays {
            children.push(rule_anchor(horizontal, offset).child(el).into_any_element());
        }

        let move_state = state.clone();
        let move_probe = group_probe.clone();
        let move_limits = limits.clone();
        let move_kinds = kinds.clone();
        let move_resize = self.on_resize.clone();
        let mixed_drag = mixed;
        let handle_count = grip_count;
        let up_state = state.clone();
        let up_state2 = state.clone();
        let up_layout = self.on_layout.clone();
        let up_layout2 = self.on_layout.clone();
        let finish = move |s: &gpui::Entity<GroupState>,
                           layout: &Option<LayoutHandler>,
                           w: &mut Window,
                           cx: &mut App| {
            if s.read(cx).drag.is_none() {
                return;
            }
            let sizes = s.update(cx, |s, _| {
                s.drag = None;
                s.sizes.clone()
            });
            if let Some(f) = layout {
                f(&sizes, w, cx);
            }
            w.refresh();
        };
        let finish2 = finish;
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .when(horizontal, |d| d.flex_row())
            .when(!horizontal, |d| d.flex_col())
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .when(dragging.is_some(), |d| {
                d.cursor(if horizontal {
                    CursorStyle::ResizeLeftRight
                } else {
                    CursorStyle::ResizeUpDown
                })
            })
            .child(probe(&group_probe, None))
            .on_mouse_move(move |e: &MouseMoveEvent, w, cx| {
                let Some((left, start, left_from, right_from)) = move_state.read(cx).drag else {
                    return;
                };
                let Some(bounds) = move_probe.read(cx).container else {
                    return;
                };
                let (pos, total) = if horizontal {
                    (e.position.x, bounds.size.width)
                } else {
                    (e.position.y, bounds.size.height)
                };
                let avail = f32::from(total) - HANDLE * handle_count as f32;
                if avail <= 0. {
                    return;
                }
                let delta_px = f32::from(pos - start);
                move_state.update(cx, |s, _| {
                    if mixed_drag {
                        resize_px(
                            &mut s.sizes,
                            &move_kinds,
                            &move_limits,
                            left,
                            left_from,
                            right_from,
                            delta_px,
                        );
                    } else {
                        resize_between(
                            &mut s.sizes,
                            &move_limits,
                            left,
                            left_from,
                            delta_px / avail * 100.,
                        );
                    }
                });
                if let Some(f) = &move_resize {
                    let sizes = move_state.read(cx).sizes.clone();
                    f(&sizes, w, cx);
                }
                w.refresh();
            })
            .on_mouse_up(MouseButton::Left, move |_, w, cx| {
                finish(&up_state, &up_layout, w, cx)
            })
            .on_mouse_up_out(MouseButton::Left, move |_, w, cx| {
                finish2(&up_state2, &up_layout2, w, cx)
            })
            .children(children)
    }
}

fn grip_handle_div(
    hid: ElementId,
    horizontal: bool,
    with_handle: bool,
    disabled: bool,
    lit: bool,
    c: crate::theme_colors::ThemeColors,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let grip = animate(
        child_id(&hid, "grip"),
        if lit {
            c.border_strong
        } else {
            c.border_default
        },
        Motion::FAST,
        window,
        cx,
    );
    div()
        .id(hid)
        .relative()
        .flex_none()
        .when(horizontal, |d| d.w(px(HANDLE)).h_full())
        .when(!horizontal, |d| d.h(px(HANDLE)).w_full())
        .when(disabled, |d| d.opacity(0.5))
        .when(with_handle, |d| {
            d.flex().items_center().justify_center().child(
                div()
                    .rounded_full()
                    .bg(grip)
                    .when(horizontal, |d| d.w(px(GRIP_THICKNESS)).h(px(GRIP_LENGTH)))
                    .when(!horizontal, |d| d.h(px(GRIP_THICKNESS)).w(px(GRIP_LENGTH))),
            )
        })
}

/// Build a standalone hairline handle (workspace [`crate::ResizeHandle`]).
/// The caller attaches drag / keyboard / reset.
pub fn paint_rule_handle(
    id: ElementId,
    horizontal: bool,
    align: ResizableHandleAlign,
    quiet: bool,
    lit: bool,
    disabled: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    // Standalone handles are absolutely positioned by the caller; paint
    // the hit area and line in the element's own box (not a 0-width flex
    // slot).
    let theme = cx.theme();
    let c = theme.colors;
    let hit = theme.desktop().splitter_hit.max(4.);
    let line_w = if lit { stroke::THICK } else { stroke::HAIRLINE };
    let line = if lit {
        c.border_focus
    } else if quiet {
        gpui::transparent_black()
    } else {
        c.border_subtle
    };
    let _ = (window, cx, disabled, hit);
    div()
        .id(id)
        .absolute()
        .flex()
        .items_center()
        .map(|d| match align {
            ResizableHandleAlign::Center => d.justify_center(),
            ResizableHandleAlign::Start => d.justify_start(),
            ResizableHandleAlign::End => d.justify_end(),
        })
        .when(!horizontal, |d| d.flex_col())
        .when(disabled, |d| d.opacity(0.5))
        .child(
            div()
                .flex_none()
                .bg(line)
                .when(horizontal, |d| d.h_full().w(px(line_w)))
                .when(!horizontal, |d| d.w_full().h(px(line_w))),
        )
}

impl gpui::prelude::FluentBuilder for ResizablePanel {}
impl gpui::prelude::FluentBuilder for ResizableHandle {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_respects_both_limits() {
        let limits = [
            Limits {
                min: 20.,
                max: 100.,
            },
            Limits {
                min: 30.,
                max: 100.,
            },
        ];
        let mut sizes = [35., 65.];
        resize_between(&mut sizes, &limits, 0, 35., 50.);
        assert_eq!(sizes, [70., 30.]);
        resize_between(&mut sizes, &limits, 0, 70., -80.);
        assert_eq!(sizes, [20., 80.]);
    }

    #[test]
    fn resize_px_grows_a_dock_against_flex() {
        let kinds = [PanelSizing::Pixels, PanelSizing::Flex, PanelSizing::Pixels];
        let limits = [
            Limits {
                min: 120.,
                max: 640.,
            },
            Limits {
                min: 0.,
                max: f32::INFINITY,
            },
            Limits {
                min: 120.,
                max: 640.,
            },
        ];
        let mut sizes = [256., 0., 256.];
        resize_px(&mut sizes, &kinds, &limits, 0, 256., 0., 40.);
        assert_eq!(sizes[0], 296.);
        resize_px(&mut sizes, &kinds, &limits, 1, 0., 256., 80.);
        // Handle between flex and right dock: moving right shrinks the right dock.
        assert_eq!(sizes[2], 176.);
        resize_px(&mut sizes, &kinds, &limits, 0, 296., 176., -1000.);
        assert_eq!(sizes[0], 120.);
    }

    #[test]
    fn rule_offsets_percent_split_and_dock_area() {
        // Split View: 0.25 | 0.50 | 0.25 as percentages.
        let kinds = [
            PanelSizing::Percent,
            PanelSizing::Percent,
            PanelSizing::Percent,
        ];
        let sizes = [25., 50., 25.];
        let lengths = panel_lengths(&sizes, &kinds, 800.);
        assert_eq!(lengths, vec![200., 400., 200.]);
        // Boundaries after panel 0 and 1.
        assert_eq!(
            rule_offset(false, 200., 25., 800., &kinds, 1),
            RuleOffset::Frac(0.25)
        );
        assert_eq!(
            rule_offset(false, 600., 75., 800., &kinds, 2),
            RuleOffset::Frac(0.75)
        );

        // Dock Area row: 256px | flex | 256px in an 1024px group.
        let kinds = [PanelSizing::Pixels, PanelSizing::Flex, PanelSizing::Pixels];
        let sizes = [256., 0., 256.];
        let lengths = panel_lengths(&sizes, &kinds, 1024.);
        assert_eq!(lengths, vec![256., 512., 256.]);
        // After the left dock: start-anchored, no flex behind the handle.
        assert_eq!(
            rule_offset(true, 256., 0., 1024., &kinds, 1),
            RuleOffset::Start(256.)
        );
        // After the flex center: end-anchored to the right dock.
        assert_eq!(
            rule_offset(true, 256. + 512., 0., 1024., &kinds, 2),
            RuleOffset::End(256.)
        );
        // Bottom dock: flex row on top, 240px below. Handle is end-anchored
        // even when extent is unknown (total falls back to the sum).
        let kinds = [PanelSizing::Flex, PanelSizing::Pixels];
        let sizes = [0., 240.];
        let lengths = panel_lengths(&sizes, &kinds, 1.); // unknown extent, avail=1
        assert_eq!(
            rule_offset(true, lengths[0], 0., lengths[0] + lengths[1], &kinds, 1),
            RuleOffset::End(240.)
        );
    }
}
