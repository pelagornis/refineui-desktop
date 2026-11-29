//! Shared expand / collapse panel (web `Accordion`, `Collapsible`, `Tree`).
//!
//! Web animates `grid-template-rows: 0fr → 1fr` over `accordionPanel` (380ms,
//! panel curve) while the inner content fades and slides from
//! `translateY(-sizeXSmall)` over `accordionContent` (260ms, content curve).
//! GPUI has no `fr` rows, so the content height is measured with a
//! [`LayoutProbe`] and the clip height is tweened instead.
//!
//! When `fill` is set (stacked workspace panels), an open panel is `flex_1`
//! all the way down so it shares leftover space with its siblings. The close
//! animation tweens from the last *allocated* height, not the content's
//! intrinsic height — otherwise collapsing a lower panel jumps to a short
//! content box and the open panels above fail to fill.

use gpui::{AnyElement, App, ElementId, IntoElement, ParentElement, Styled, Window, div, px};
use refineui_foundation::spacing;

use crate::motion::{Motion, animate, child_id, probe, use_layout_probe};

/// How a filling stacked panel should size itself this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FillSize {
    /// Open and settled (or opening): grow with siblings.
    Flex,
    /// Closing: fixed clip height, tweened from the last allocated size.
    Clip(f32),
    /// Fully closed: omit the panel.
    Hidden,
}

/// Decide the fill-mode clip. `last_filled` is the last settled allocated
/// height (not a live measurement of the clip itself, which would compound
/// `h * t` every frame).
pub(crate) fn fill_size(open: bool, height_t: f32, last_filled: Option<f32>) -> FillSize {
    if open {
        FillSize::Flex
    } else if height_t <= 0.001 {
        FillSize::Hidden
    } else {
        let from = last_filled.unwrap_or(0.);
        FillSize::Clip((from * height_t).max(0.))
    }
}

/// Render `content` (built only while visible) inside an animated clip.
pub(crate) fn collapse_panel(
    id: &ElementId,
    open: bool,
    window: &mut Window,
    cx: &mut App,
    content: impl FnOnce(&mut Window, &mut App) -> AnyElement,
) -> Option<AnyElement> {
    collapse_panel_with(id, open, false, window, cx, content)
}

/// Like [`collapse_panel`], with `fill` so an open stacked panel can grow.
pub(crate) fn collapse_panel_with(
    id: &ElementId,
    open: bool,
    fill: bool,
    window: &mut Window,
    cx: &mut App,
    content: impl FnOnce(&mut Window, &mut App) -> AnyElement,
) -> Option<AnyElement> {
    let height_t = animate(
        child_id(id, "h"),
        if open { 1.0f32 } else { 0.0 },
        Motion::ACCORDION_PANEL,
        window,
        cx,
    );
    let content_t = animate(
        child_id(id, "c"),
        if open { 1.0f32 } else { 0.0 },
        Motion::ACCORDION_CONTENT,
        window,
        cx,
    );
    if !open && height_t <= 0.001 {
        return None;
    }
    let measure = use_layout_probe(&child_id(id, "probe"), window, cx);
    let last_h = window.use_keyed_state(child_id(id, "fill-h"), cx, |_, _| 0.0f32);
    let settled_open = open && height_t >= 0.999;

    // Record the allocated height only while the panel is settled and
    // filling, so a close tween starts from the flex share, not from a
    // shrinking clip (which would compound).
    if fill
        && settled_open
        && let Some(h) = measure.read(cx).container.map(|b| f32::from(b.size.height))
        && h > 1.
    {
        last_h.update(cx, |s, _| *s = h);
    }

    if fill {
        match fill_size(open, height_t, {
            let h = *last_h.read(cx);
            (h > 1.).then_some(h)
        }) {
            FillSize::Hidden => return None,
            FillSize::Flex => {
                let inner = div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .opacity(content_t)
                    .mt(px(-(1. - content_t) * spacing::X_SMALL))
                    .child(content(window, cx));
                return Some(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(probe(&measure, None))
                        .child(inner)
                        .into_any_element(),
                );
            }
            FillSize::Clip(h) => {
                let inner = div()
                    .relative()
                    .w_full()
                    .opacity(content_t)
                    .mt(px(-(1. - content_t) * spacing::X_SMALL))
                    .child(content(window, cx));
                return Some(
                    div()
                        .w_full()
                        .flex_none()
                        .h(px(h))
                        .overflow_hidden()
                        .child(inner)
                        .into_any_element(),
                );
            }
        }
    }

    let measured = measure.read(cx).container.map(|b| b.size.height);
    let inner = div()
        .relative()
        .flex_none()
        .w_full()
        .opacity(content_t)
        .mt(px(-(1. - content_t) * spacing::X_SMALL))
        .child(content(window, cx))
        .child(probe(&measure, None));
    // Clip only while the height is tweening. A settled open panel must not
    // axis-align-clip children (e.g. Activity Bar corner badges that overhang
    // their icon box into the bar padding).
    Some(
        div()
            .w_full()
            .flex()
            .flex_col()
            .when(!settled_open, |d| d.overflow_hidden())
            .when_some(measured.filter(|_| !settled_open), |d, h| d.h(h * height_t))
            .when(measured.is_none() && !open, |d| {
                d.h(px(0.)).overflow_hidden()
            })
            .child(inner)
            .into_any_element(),
    )
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_open_is_flex_in_every_order() {
        // Opening, settled, or mid-open: flex so siblings can share space.
        for t in [0.0, 0.4, 1.0] {
            assert_eq!(fill_size(true, t, Some(200.)), FillSize::Flex);
        }
        assert_eq!(fill_size(true, 1.0, None), FillSize::Flex);
    }

    #[test]
    fn fill_close_tweens_from_last_allocated_height() {
        assert_eq!(fill_size(false, 1.0, Some(240.)), FillSize::Clip(240.));
        assert_eq!(fill_size(false, 0.5, Some(240.)), FillSize::Clip(120.));
        assert_eq!(fill_size(false, 0.0, Some(240.)), FillSize::Hidden);
        // No measurement yet: clip to 0 rather than inventing a height.
        assert_eq!(fill_size(false, 0.5, None), FillSize::Clip(0.));
    }

    #[test]
    fn fill_close_does_not_compound_live_height() {
        // A live probe of the clip itself would shrink exponentially
        // (h := h * t each frame). We always use the frozen last_filled.
        let last = 180.;
        let mid = fill_size(false, 0.5, Some(last));
        assert_eq!(mid, FillSize::Clip(90.));
        // Next frame still uses 180, not 90.
        assert_eq!(fill_size(false, 0.25, Some(last)), FillSize::Clip(45.));
    }
}
