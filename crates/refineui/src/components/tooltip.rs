//! Tooltip — web `Tooltip`.
//!
//! Wraps a trigger and, on hover, paints a frosted rounded bubble anchored to
//! that trigger's bounds (not the pointer). The bubble is lifted with
//! [`crate::layer`] at [`crate::foundation::LayerOrder::Tooltip`] so it
//! always paints above the trigger — including when the preferred side is
//! [`AnchorSide::Top`] (Above), where an in-tree sibling would otherwise
//! be covered by the button.
//!
//! Attach with [`Tooltip::new`] (or `Button` / `Toggle`'s `.tooltip(text)`
//! shorthand). Placement flips when the preferred side does not fit.
//!
//! Matches the current web kit: no beak/arrow; gap is `sizeXSmall`.

use std::time::Duration;

use gpui::{
    AnyElement, App, ElementId, Entity, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, anchored, div, point, prelude::*, px,
};

use refineui_foundation::{radius, size::component, spacing, stroke, typography::role};

use crate::components::positioning::{
    AnchorAlign, AnchorSide, AnchoredLayout, CollisionOptions, DEFAULT_COLLISION_PADDING,
    PlacementRect, PlacementViewport, place_anchored,
};
use crate::foundation::LayerOrder;
use crate::motion::{Motion, child_id, presence, probe, use_layout_probe};
use crate::{ActiveTheme, Elevation, Kbd, StyledExt};

/// Web `Tooltip` hover delay (`delayMs = 120`).
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(120);

/// Gap between the trigger and the panel — web `spacings.sizeXSmall`.
pub fn tooltip_side_offset() -> f32 {
    spacing::X_SMALL
}

/// Collision options used by a live tooltip (`collision_padding` 10, gap
/// [`tooltip_side_offset`] unless overridden).
pub fn tooltip_collision_options(side_offset: Option<f32>) -> CollisionOptions {
    CollisionOptions::new()
        .collision_padding(DEFAULT_COLLISION_PADDING)
        .side_offset(side_offset.unwrap_or_else(tooltip_side_offset))
}

/// Place a tooltip panel on `preferred`, centered on the trigger edge,
/// flipping when that side does not fit.
pub fn place_tooltip(
    trigger: PlacementRect,
    viewport: PlacementViewport,
    desired_width: f32,
    desired_height: f32,
    preferred: AnchorSide,
    align: AnchorAlign,
    opts: CollisionOptions,
) -> AnchoredLayout {
    place_anchored(
        trigger,
        viewport,
        desired_width,
        desired_height,
        preferred,
        align,
        opts,
    )
}

/// A tooltip attached to a trigger child.
///
/// ```ignore
/// Tooltip::new("save-tip", "Save")
///     .shortcut("⌘S")
///     .placement(AnchorSide::Top)
///     .child(Button::new("save", "Save"))
/// ```
#[derive(IntoElement)]
pub struct Tooltip {
    id: ElementId,
    text: SharedString,
    shortcut: Option<SharedString>,
    action: Option<SharedString>,
    placement: AnchorSide,
    align: AnchorAlign,
    side_offset: Option<f32>,
    delay: Duration,
    /// When `Some`, the open state is controlled (used by docs / screenshots).
    open: Option<bool>,
    trigger: Option<AnyElement>,
}

impl Tooltip {
    /// New tooltip wrapping a trigger.
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            shortcut: None,
            action: None,
            placement: AnchorSide::Bottom,
            align: AnchorAlign::Center,
            side_offset: None,
            delay: TOOLTIP_DELAY,
            open: None,
            trigger: None,
        }
    }

    /// Trigger to wrap.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.trigger = Some(child.into_any_element());
        self
    }

    /// Optional shortcut label shown next to the text.
    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Resolve the shortcut from a registered keymap action id.
    pub fn action(mut self, action: impl Into<SharedString>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Preferred side of the trigger (web `side`).
    pub fn placement(mut self, side: AnchorSide) -> Self {
        self.placement = side;
        self
    }

    /// Alignment along the facing edge (web `align`).
    pub fn align(mut self, align: AnchorAlign) -> Self {
        self.align = align;
        self
    }

    /// Gap between the trigger and the panel.
    pub fn side_offset(mut self, offset: f32) -> Self {
        self.side_offset = Some(offset.max(0.));
        self
    }

    /// Hover delay before opening.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Force the tooltip open or closed, skipping hover. Used by docs /
    /// screenshots so every side can be captured without a pointer.
    pub fn open(mut self, open: bool) -> Self {
        self.open = Some(open);
        self
    }

    /// Render a static tooltip bubble (used by docs / screenshots).
    pub fn bubble(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
        bubble(text.into(), None, cx)
    }
}

#[derive(Default)]
struct TipHover {
    hovered: bool,
    open: bool,
    generation: u64,
}

fn bubble(text: SharedString, shortcut: Option<SharedString>, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let c = theme.colors;
    // Web Tooltip: frosted rounded panel, no beak; hairline border + surface shadow.
    let (chrome, shadows) = crate::components::floating::floating_chrome(
        crate::SurfaceKind::Tooltip,
        radius::XX_LARGE,
        None,
        theme.floating_fill(),
        c.border_default,
        theme.shadow(Elevation::SURFACE),
        cx,
    );
    div()
        .relative()
        .max_w(px(component::TOOLTIP_MAX_WIDTH))
        .flex()
        .flex_col()
        .rounded(px(radius::XX_LARGE))
        .shadow(shadows)
        .children(chrome)
        .text_color(c.foreground_primary)
        .font_family(theme.font_family.clone())
        .text_style_token(role::BODY_XS)
        .whitespace_nowrap()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::X_SMALL))
                .px(px(spacing::MEDIUM + stroke::HAIRLINE))
                .py(px(spacing::SMALL + stroke::HAIRLINE))
                .child(text)
                .when_some(shortcut, |this, s| this.child(Kbd::new(s))),
        )
}

fn schedule_show(
    state: Entity<TipHover>,
    generation: u64,
    delay: Duration,
    window: &mut Window,
    cx: &mut App,
) {
    if delay.is_zero() {
        state.update(cx, |s, cx| {
            if s.generation == generation && s.hovered && !s.open {
                s.open = true;
                cx.notify();
            }
        });
        return;
    }
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(delay).await;
            cx.update(|_, cx| {
                state.update(cx, |s, cx| {
                    if s.generation == generation && s.hovered && !s.open {
                        s.open = true;
                        cx.notify();
                    }
                });
            })
            .ok();
        })
        .detach();
}

impl RenderOnce for Tooltip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shortcut = match (&self.shortcut, &self.action) {
            (Some(s), _) => Some(s.clone()),
            (None, Some(action)) => {
                crate::interaction::keymap::shortcut_for(action, cx).map(Into::into)
            }
            (None, None) => None,
        };
        let hover =
            window.use_keyed_state(child_id(&self.id, "hover"), cx, |_, _| TipHover::default());
        let is_open = self.open.unwrap_or_else(|| hover.read(cx).open);
        let p = presence(
            child_id(&self.id, "presence"),
            is_open,
            Motion::new(
                crate::motion::duration::FAST,
                crate::motion::easing::EMPHASIZED,
            ),
            Motion::FAST,
            window,
            cx,
        );
        let measure = use_layout_probe(&self.id, window, cx);
        let preferred = self.placement;
        let align = self.align;
        let opts = tooltip_collision_options(self.side_offset);
        let viewport = PlacementViewport::from_size(window.viewport_size());
        let placed = {
            let m = measure.read(cx);
            match (m.container, m.items.first().copied().flatten()) {
                (Some(t), Some(panel)) => Some(place_tooltip(
                    PlacementRect::from_bounds(t),
                    viewport,
                    f32::from(panel.size.width),
                    f32::from(panel.size.height),
                    preferred,
                    align,
                    opts,
                )),
                _ => None,
            }
        };
        let measured = placed.is_some();
        let (pos, resolved_side) = match (placed, measure.read(cx).container) {
            (Some(l), _) => (point(px(l.x), px(l.y)), l.side),
            (None, Some(t)) => {
                let gap = px(opts.side_offset);
                let pos = match preferred {
                    AnchorSide::Bottom => point(t.origin.x, t.bottom() + gap),
                    AnchorSide::Top => point(t.origin.x, t.origin.y),
                    AnchorSide::Right => point(t.right() + gap, t.origin.y),
                    AnchorSide::Left => point(t.origin.x, t.origin.y),
                };
                (pos, preferred)
            }
            _ => (point(px(0.), px(0.)), preferred),
        };
        let delay = self.delay;
        let controlled = self.open.is_some();
        let slide = spacing::X_SMALL * (1. - p.progress);
        let slide_pt = match resolved_side {
            AnchorSide::Bottom => point(px(0.), px(slide)),
            AnchorSide::Top => point(px(0.), px(-slide)),
            AnchorSide::Right => point(px(slide), px(0.)),
            AnchorSide::Left => point(px(-slide), px(0.)),
        };

        let overlay = p.mounted.then(|| {
            let panel = bubble(self.text.clone(), shortcut, cx).child(probe(&measure, Some(0)));
            crate::layer(
                anchored()
                    .position(pos + slide_pt)
                    .snap_to_window_with_margin(px(opts.collision_padding))
                    .child(
                        div()
                            .id("tooltip-panel")
                            .opacity(if measured { p.progress } else { 0. })
                            .child(panel),
                    ),
            )
            .priority(LayerOrder::Tooltip.priority())
            .into_any_element()
        });

        div()
            .id(self.id)
            .relative()
            .flex_none()
            .child(
                div()
                    .id("trigger")
                    .relative()
                    .child(probe(&measure, None))
                    .when(!controlled, |d| {
                        let hover_in = hover.clone();
                        d.on_hover(move |hovered, window, cx| {
                            let hovered = *hovered;
                            let (generation, should_show) = hover_in.update(cx, |s, cx| {
                                if s.hovered == hovered {
                                    return (s.generation, false);
                                }
                                s.hovered = hovered;
                                s.generation = s.generation.wrapping_add(1);
                                if !hovered {
                                    s.open = false;
                                }
                                cx.notify();
                                (s.generation, hovered)
                            });
                            if should_show {
                                schedule_show(hover_in.clone(), generation, delay, window, cx);
                            }
                        })
                    })
                    .children(self.trigger),
            )
            .children(overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::positioning::{
        AnchorAlign, AnchorSide, PlacementRect, PlacementViewport,
    };

    const VIEW: PlacementViewport = PlacementViewport {
        width: 800.,
        height: 600.,
    };

    fn trigger(x: f32, y: f32, w: f32, h: f32) -> PlacementRect {
        PlacementRect::new(x, y, w, h)
    }

    fn opts() -> CollisionOptions {
        tooltip_collision_options(None)
    }

    fn place(t: PlacementRect, tip_w: f32, tip_h: f32, preferred: AnchorSide) -> AnchoredLayout {
        place_tooltip(
            t,
            VIEW,
            tip_w,
            tip_h,
            preferred,
            AnchorAlign::Center,
            opts(),
        )
    }

    #[test]
    fn default_gap_is_size_x_small() {
        assert_eq!(tooltip_side_offset(), spacing::X_SMALL);
    }

    #[test]
    fn below_when_there_is_room() {
        let t = trigger(200., 80., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Bottom);
        assert_eq!(l.side, AnchorSide::Bottom);
        assert_eq!(l.y, t.bottom() + tooltip_side_offset());
        assert!((l.x + l.width / 2. - t.center_x()).abs() < 0.01);
    }

    #[test]
    fn above_when_requested_and_there_is_room() {
        let t = trigger(200., 200., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Top);
        assert_eq!(l.side, AnchorSide::Top);
        assert_eq!(l.y + l.height + tooltip_side_offset(), t.y);
    }

    #[test]
    fn flips_to_top_when_the_bottom_does_not_fit() {
        let t = trigger(200., 560., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Bottom);
        assert_eq!(l.side, AnchorSide::Top);
    }

    #[test]
    fn flips_to_bottom_when_the_top_does_not_fit() {
        let t = trigger(200., 10., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Top);
        assert_eq!(l.side, AnchorSide::Bottom);
    }

    #[test]
    fn left_when_there_is_room() {
        let t = trigger(300., 200., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Left);
        assert_eq!(l.side, AnchorSide::Left);
        assert_eq!(l.x + l.width + tooltip_side_offset(), t.x);
    }

    #[test]
    fn right_when_there_is_room() {
        let t = trigger(200., 200., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Right);
        assert_eq!(l.side, AnchorSide::Right);
        assert_eq!(l.x, t.right() + tooltip_side_offset());
    }

    #[test]
    fn flips_to_left_when_the_right_does_not_fit() {
        let t = trigger(700., 200., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Right);
        assert_eq!(l.side, AnchorSide::Left);
    }

    #[test]
    fn flips_to_right_when_the_left_does_not_fit() {
        let t = trigger(20., 200., 80., 32.);
        let l = place(t, 120., 28., AnchorSide::Left);
        assert_eq!(l.side, AnchorSide::Right);
    }

    #[test]
    fn custom_side_offset_is_respected() {
        let t = trigger(200., 80., 80., 32.);
        let l = place_tooltip(
            t,
            VIEW,
            120.,
            28.,
            AnchorSide::Bottom,
            AnchorAlign::Center,
            CollisionOptions::new()
                .collision_padding(DEFAULT_COLLISION_PADDING)
                .side_offset(20.),
        );
        assert_eq!(l.y, t.bottom() + 20.);
    }

    #[test]
    fn placement_ignores_a_pointer_position() {
        let t = trigger(200., 80., 80., 32.);
        let a = place(t, 120., 28., AnchorSide::Bottom);
        let b = place(t, 120., 28., AnchorSide::Bottom);
        assert_eq!(a.x, b.x);
        assert_eq!(a.y, b.y);
    }
}
