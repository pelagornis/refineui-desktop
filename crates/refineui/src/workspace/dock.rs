//! Dock and Dock Area (brief §6 Composition).
//!
//! * [`Dock`] — one window edge (left, right, bottom) holding a
//!   [`PanelGroup`]. Its inner edge is a quiet [`ResizeHandle`] (the
//!   container's hairline border is the rest state); sizes are clamped to
//!   `min`…`max` and reported through `on_resize`. The group header gets
//!   Maximize / Restore and Hide buttons. Dropping a [`PanelDrag`] on the
//!   dock appends it (the strip itself reports precise slots); while a
//!   panel drag hovers, the dock tints `backgroundBrandSubtle`.
//! * [`DockArea`] — center + docks, laid out with nested [`super::SplitView`]s
//!   (pixel-sized docks and a flex center, SplitView grip handles). While a
//!   panel is being dragged, edge drop zones appear along the center's
//!   left, right and bottom edges so a panel can go to a hidden dock.
//!   `.zoomed(side)` fills the area with that dock. Inside an
//!   [`crate::ApplicationShell`] pass it to `.workspace(area)` so the
//!   docks become F6 regions; the shell then sizes the docks and each
//!   Dock draws its own rule handle.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, div,
    prelude::*, px,
};
use refineui_foundation::{spacing, stroke, typography::role};

use super::is_dragging;
use super::layout::{DockSide, SplitAxis};
use super::panel::{PanelDrag, PanelGroup};
use super::split_view::{
    HandleAlign, ResizeDrag, ResizeHandle, SplitPaneSize, SplitView, hold_resize_cursor,
};
use crate::motion::child_id;
use crate::{ActiveTheme, Button, IconName, StyledExt, drop_target_plate, drop_target_wash};

type SizeHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type Action = Rc<dyn Fn(&mut Window, &mut App)>;
type PanelDropHandler = Rc<dyn Fn(&PanelDrag, &mut Window, &mut App)>;

/// Clamp a dock size (`min` wins when the limits cross).
pub fn clamp_dock_size(size: f32, min: f32, max: f32) -> f32 {
    if !size.is_finite() {
        return if size > 0. { max } else { min };
    }
    size.max(min).min(max.max(min))
}

/// One dock. See the module docs.
#[derive(IntoElement)]
pub struct Dock {
    id: ElementId,
    side: DockSide,
    size: f32,
    min: f32,
    max: f32,
    default_size: Option<f32>,
    group: Option<PanelGroup>,
    content: Option<AnyElement>,
    pub(crate) zoomed: bool,
    on_resize: Option<SizeHandler>,
    on_zoom: Option<Action>,
    on_hide: Option<Action>,
    on_drop: Option<PanelDropHandler>,
    /// When false the parent (a Resizable Dock Area) owns the edge handle.
    edge_handle: bool,
}

impl Dock {
    /// Dock on `side`.
    pub fn new(id: impl Into<ElementId>, side: DockSide) -> Self {
        Self {
            id: id.into(),
            side,
            size: match side {
                DockSide::Bottom => 240.,
                _ => 256.,
            },
            min: 120.,
            max: 640.,
            default_size: None,
            group: None,
            content: None,
            zoomed: false,
            on_resize: None,
            on_zoom: None,
            on_hide: None,
            on_drop: None,
            edge_handle: true,
        }
    }

    /// Width (side docks) or height (bottom), px.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Size limits, px (default 120…640).
    pub fn limits(mut self, min: f32, max: f32) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// Size restored by double-clicking the edge.
    pub fn default_size(mut self, size: f32) -> Self {
        self.default_size = Some(size);
        self
    }

    /// The dock's panels (gets the zoom / hide buttons).
    pub fn group(mut self, group: PanelGroup) -> Self {
        self.group = Some(group.side(self.side));
        self
    }

    /// Custom content instead of a [`PanelGroup`].
    pub fn child(mut self, e: impl IntoElement) -> Self {
        self.content = Some(e.into_any_element());
        self
    }

    /// Filling the workspace (shows Restore instead of Maximize).
    pub fn zoomed(mut self, zoomed: bool) -> Self {
        self.zoomed = zoomed;
        self
    }

    /// New size from the edge handle.
    pub fn on_resize(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }

    /// Maximize / Restore pressed.
    pub fn on_zoom(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_zoom = Some(Rc::new(f));
        self
    }

    /// Hide pressed.
    pub fn on_hide(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_hide = Some(Rc::new(f));
        self
    }

    /// A panel dropped on the dock outside its strip (append).
    pub fn on_drop(mut self, f: impl Fn(&PanelDrag, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(f));
        self
    }

    /// The side.
    pub fn side(&self) -> DockSide {
        self.side
    }

    /// Current size.
    pub fn current_size(&self) -> f32 {
        self.size
    }
}

impl RenderOnce for Dock {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let side = self.side;
        let (min, max, size) = (self.min, self.max, self.size);
        let wash = drop_target_wash(cx);
        let dragging_panel = is_dragging::<PanelDrag>(cx);

        let mut group = self.group;
        if let Some(g) = group.take() {
            let zoom_label = if self.zoomed {
                "Restore panel size"
            } else {
                "Maximize panel"
            };
            let mut g = g;
            if let Some(f) = self.on_zoom.clone() {
                g = g.action(
                    Button::ghost_icon(child_id(&self.id, "zoom"), IconName::FullScreenMaximize)
                        .selected(self.zoomed)
                        .tooltip(zoom_label)
                        .on_click(move |_, w, cx| f(w, cx)),
                );
            }
            if let Some(f) = self.on_hide.clone() {
                g = g.action(
                    Button::dismiss(child_id(&self.id, "hide"))
                        .tooltip("Hide panel")
                        .on_click(move |_, w, cx| f(w, cx)),
                );
            }
            group = Some(g);
        }

        let mut root = div()
            .id(self.id.clone())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .children(group)
            .children(self.content);

        if let Some(f) = self.on_drop.clone() {
            root = root
                .on_drop::<PanelDrag>(move |d, w, cx| f(d, w, cx))
                .when(dragging_panel, |d| {
                    d.drag_over::<PanelDrag>(move |s, _, _, _| s.bg(wash))
                });
        }

        if let (Some(on_resize), false, true) =
            (self.on_resize.clone(), self.zoomed, self.edge_handle)
        {
            let axis = if side == DockSide::Bottom {
                SplitAxis::Vertical
            } else {
                SplitAxis::Horizontal
            };
            let id = self.id.clone();
            let drag_resize = on_resize.clone();
            root = root.on_drag_move::<ResizeDrag>(move |e, w, cx| {
                if e.drag(cx).owner != id {
                    return;
                }
                hold_resize_cursor(axis, w, cx);
                let b = e.bounds;
                let p = e.event.position;
                let next = f32::from(match side {
                    DockSide::Left => p.x - b.left(),
                    DockSide::Right => b.right() - p.x,
                    DockSide::Bottom => b.bottom() - p.y,
                });
                let next = clamp_dock_size(next, min, max);
                if (next - size).abs() >= 0.5 {
                    drag_resize(next, w, cx);
                }
            });
            let step_resize = on_resize.clone();
            let reset_resize = on_resize.clone();
            let default_size = self.default_size;
            let handle = ResizeHandle::new(child_id(&self.id, "edge"), axis)
                .quiet(true)
                .align(match side {
                    DockSide::Left => HandleAlign::End,
                    _ => HandleAlign::Start,
                })
                .drag(ResizeDrag {
                    owner: self.id.clone(),
                    index: 0,
                })
                .on_step(move |delta, w, cx| {
                    // The handle moves by `delta`; left grows with it.
                    let grow = if side == DockSide::Left {
                        delta
                    } else {
                        -delta
                    };
                    step_resize(clamp_dock_size(size + grow, min, max), w, cx);
                })
                .on_reset(move |w, cx| {
                    if let Some(d) = default_size {
                        reset_resize(clamp_dock_size(d, min, max), w, cx);
                    }
                });
            let edge = div().absolute().child(handle);
            let edge = match side {
                DockSide::Left => edge.top_0().bottom_0().right_0().w(px(0.)),
                DockSide::Right => edge.top_0().bottom_0().left_0().w(px(0.)),
                DockSide::Bottom => edge.left_0().right_0().top_0().h(px(0.)),
            };
            root = root.child(edge);
        }
        root
    }
}

type EdgeDrop = Rc<dyn Fn(&PanelDrag, DockSide, &mut Window, &mut App)>;

/// Center + docks. See the module docs.
#[derive(IntoElement)]
pub struct DockArea {
    id: ElementId,
    center: Option<AnyElement>,
    left: Option<Dock>,
    right: Option<Dock>,
    bottom: Option<Dock>,
    zoomed: Option<DockSide>,
    on_edge_drop: Option<EdgeDrop>,
}

/// A [`DockArea`] split into shell regions.
pub(crate) struct DockParts {
    pub left: Option<(AnyElement, f32)>,
    pub right: Option<(AnyElement, f32)>,
    pub bottom: Option<(AnyElement, f32)>,
    pub center: AnyElement,
}

impl DockArea {
    /// Empty area.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            center: None,
            left: None,
            right: None,
            bottom: None,
            zoomed: None,
            on_edge_drop: None,
        }
    }

    /// The editor area.
    pub fn center(mut self, e: impl IntoElement) -> Self {
        self.center = Some(e.into_any_element());
        self
    }

    /// A visible dock (its side decides where it goes).
    pub fn dock(mut self, dock: Dock) -> Self {
        match dock.side {
            DockSide::Left => self.left = Some(dock),
            DockSide::Right => self.right = Some(dock),
            DockSide::Bottom => self.bottom = Some(dock),
        }
        self
    }

    /// Fill the area with the dock on this side.
    pub fn zoomed(mut self, side: Option<DockSide>) -> Self {
        self.zoomed = side;
        self
    }

    /// A panel was dropped on an edge zone.
    pub fn on_edge_drop(
        mut self,
        f: impl Fn(&PanelDrag, DockSide, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_edge_drop = Some(Rc::new(f));
        self
    }

    pub(crate) fn into_parts(mut self, cx: &App) -> DockParts {
        let center_el = self.center.take();
        let edge = self.on_edge_drop.clone();
        let show_edges = edge.is_some() && is_dragging::<PanelDrag>(cx);
        if let Some(side) = self.zoomed {
            let dock = match side {
                DockSide::Left => self.left.take(),
                DockSide::Right => self.right.take(),
                DockSide::Bottom => self.bottom.take(),
            };
            if let Some(mut d) = dock {
                d.zoomed = true;
                return DockParts {
                    left: None,
                    right: None,
                    bottom: None,
                    center: div().size_full().child(d).into_any_element(),
                };
            }
        }
        let mut center = div()
            .id(child_id(&self.id, "center"))
            .relative()
            .size_full()
            .children(center_el);
        if let (true, Some(f)) = (show_edges, edge) {
            let c = cx.theme().colors;
            let wash = drop_target_wash(cx);
            for side in DockSide::ALL {
                let f = f.clone();
                let zone = div()
                    .id(ElementId::NamedChild(
                        Box::new(self.id.clone()),
                        format!("edge:{side:?}").into(),
                    ))
                    .absolute()
                    .p(px(spacing::XX_SMALL))
                    .on_drop::<PanelDrag>(move |d, w, cx| f(d, side, w, cx))
                    .child(
                        drop_target_plate(cx)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_style_token(role::CAPTION_MD)
                            .text_color(c.foreground_brand)
                            .child(match side {
                                DockSide::Left => "Left dock",
                                DockSide::Right => "Right dock",
                                DockSide::Bottom => "Bottom dock",
                            }),
                    )
                    .drag_over::<PanelDrag>(move |s, _, _, _| s.bg(wash));
                let zone = match side {
                    DockSide::Left => zone.left_0().top_0().bottom(px(EDGE_ZONE)).w(px(EDGE_ZONE)),
                    DockSide::Right => zone
                        .right_0()
                        .top_0()
                        .bottom(px(EDGE_ZONE))
                        .w(px(EDGE_ZONE)),
                    DockSide::Bottom => zone.left_0().right_0().bottom_0().h(px(EDGE_ZONE)),
                };
                center = center.child(zone);
            }
        }
        let part = |d: Option<Dock>| d.map(|d| (d.size, d.into_any_element()));
        DockParts {
            left: part(self.left).map(|(s, e)| (e, s)),
            right: part(self.right).map(|(s, e)| (e, s)),
            bottom: part(self.bottom).map(|(s, e)| (e, s)),
            center: center.into_any_element(),
        }
    }
}

/// Thickness of a [`DockArea`] edge drop zone, px.
pub const EDGE_ZONE: f32 = 56.;

fn wrap_side_dock(el: AnyElement, start_border: bool, cx: &App) -> AnyElement {
    let c = cx.theme().colors;
    let hair = px(stroke::HAIRLINE);
    let (fill, layer) = crate::material::chrome(crate::SurfaceKind::Sidebar, c.surface_sunken, cx);
    let mut d = div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(fill)
        .children(layer)
        .border_color(c.border_subtle)
        .child(el);
    d = if start_border {
        d.border_l(hair)
    } else {
        d.border_r(hair)
    };
    d.into_any_element()
}

impl Dock {
    fn take_slot(mut self) -> (AnyElement, f32, f32, f32, Option<f32>, Option<SizeHandler>) {
        self.edge_handle = false;
        let size = self.size;
        let min = self.min;
        let max = self.max;
        let default_size = self.default_size;
        let on_resize = self.on_resize.clone();
        (
            self.into_any_element(),
            size,
            min,
            max,
            default_size,
            on_resize,
        )
    }
}

impl RenderOnce for DockArea {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.theme().colors;
        let id = self.id.clone();
        // Zoom still goes through into_parts so edge zones and shell-style
        // filling stay in one place.
        if self.zoomed.is_some() {
            let parts = self.into_parts(cx);
            return div()
                .id(id)
                .size_full()
                .flex()
                .bg(c.background_primary)
                .child(parts.center)
                .into_any_element();
        }

        // Nested SplitViews: pixel docks + flex center, quiet rule handles.
        let left = self.left.map(|d| {
            let (el, size, min, max, default, on_resize) = d.take_slot();
            (
                wrap_side_dock(el, false, cx),
                size,
                min,
                max,
                default,
                on_resize,
            )
        });
        let right = self.right.map(|d| {
            let (el, size, min, max, default, on_resize) = d.take_slot();
            (
                wrap_side_dock(el, true, cx),
                size,
                min,
                max,
                default,
                on_resize,
            )
        });
        let bottom = self.bottom.map(|d| d.take_slot());

        let mut rest = DockArea::new(id.clone());
        rest.center = self.center;
        rest.on_edge_drop = self.on_edge_drop;
        let center = rest.into_parts(cx).center;

        let mut row = SplitView::horizontal(child_id(&id, "row"));
        let mut row_cbs: Vec<(usize, Option<SizeHandler>)> = Vec::new();
        let mut ix = 0usize;
        if let Some((el, size, min, max, default, on_resize)) = left {
            let mut size_spec = SplitPaneSize::pixels(size, min, max);
            if let Some(d) = default {
                size_spec = SplitPaneSize::pixels_with_default(size, min, max, d);
            }
            row = row.pane(el, size_spec);
            row_cbs.push((ix, on_resize));
            ix += 1;
        }
        row = row.pane(center, SplitPaneSize::Flex);
        ix += 1;
        if let Some((el, size, min, max, default, on_resize)) = right {
            let mut size_spec = SplitPaneSize::pixels(size, min, max);
            if let Some(d) = default {
                size_spec = SplitPaneSize::pixels_with_default(size, min, max, d);
            }
            row = row.pane(el, size_spec);
            row_cbs.push((ix, on_resize));
        }
        if !row_cbs.is_empty() {
            let cbs = row_cbs.clone();
            let reset_cbs = row_cbs;
            row = row
                .on_resize(move |sizes, w, cx| {
                    for (i, cb) in &cbs {
                        if let Some(cb) = cb {
                            cb(sizes[*i], w, cx);
                        }
                    }
                })
                .on_pane_reset(move |i, default, w, cx| {
                    for (ix, cb) in &reset_cbs {
                        if *ix == i
                            && let Some(cb) = cb
                        {
                            cb(default, w, cx);
                        }
                    }
                });
        }

        let mut col = SplitView::vertical(child_id(&id, "col"));
        col = col.pane(row, SplitPaneSize::Flex);
        if let Some((el, size, min, max, default, on_resize)) = bottom {
            let wrapped = div()
                .size_full()
                .overflow_hidden()
                .child(el)
                .into_any_element();
            let mut size_spec = SplitPaneSize::pixels(size, min, max);
            if let Some(d) = default {
                size_spec = SplitPaneSize::pixels_with_default(size, min, max, d);
            }
            col = col.pane(wrapped, size_spec);
            if let Some(cb) = on_resize {
                let live = cb.clone();
                col = col
                    .on_resize(move |sizes, w, cx| {
                        if let Some(v) = sizes.last() {
                            live(*v, w, cx);
                        }
                    })
                    .on_pane_reset(move |_i, default, w, cx| cb(default, w, cx));
            }
        }

        div()
            .id(id)
            .size_full()
            .flex()
            .bg(c.background_primary)
            .child(col)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_sizes_clamp() {
        assert_eq!(clamp_dock_size(50., 120., 640.), 120.);
        assert_eq!(clamp_dock_size(900., 120., 640.), 640.);
        assert_eq!(clamp_dock_size(300., 120., 640.), 300.);
        assert_eq!(clamp_dock_size(f32::INFINITY, 120., 640.), 640.);
        assert_eq!(clamp_dock_size(f32::NEG_INFINITY, 120., 640.), 120.);
        // Crossed limits: min wins as the floor.
        assert_eq!(clamp_dock_size(10., 200., 100.), 200.);
    }
}
