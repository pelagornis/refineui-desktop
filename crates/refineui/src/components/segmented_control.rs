//! SegmentedControl — web `SegmentedControl`.

use std::rc::Rc;

use gpui::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};

use gpui::CursorStyle;
use refineui_foundation::{spacing, typography::role};

use crate::motion::{
    Motion, TrackInteraction, animate, child_id, focus_visible, probe, use_interaction,
    use_layout_probe,
};
use crate::{ActiveTheme, ControlSize, Icon, IconName, IconSize, StyledExt};

/// One segment.
#[derive(Clone)]
pub struct Segment {
    label: SharedString,
    icon: Option<IconName>,
}

impl<T: Into<SharedString>> From<T> for Segment {
    fn from(label: T) -> Self {
        Self {
            label: label.into(),
            icon: None,
        }
    }
}

impl Segment {
    /// Segment with an icon.
    pub fn with_icon(label: impl Into<SharedString>, icon: IconName) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
        }
    }
}

/// A row of mutually exclusive segments (web `SegmentedControl`).
///
/// Neutral pill track (`backgroundSurfaceHover`, `p-xx-small`, no border) with a
/// primary indicator (`backgroundPrimary`) that slides to the selected item —
/// transform over `duration-medium`, width over `duration-slow`, both
/// emphasized. Selected text is `foregroundPrimary`; others
/// `foregroundSecondary`, hover `foregroundPrimary` (selected labels do not
/// change on hover).
#[derive(IntoElement)]
pub struct SegmentedControl {
    id: ElementId,
    segments: Vec<Segment>,
    selected: usize,
    size: ControlSize,
    full_width: bool,
    disabled: bool,
    on_change: Option<Rc<dyn Fn(&usize, &mut Window, &mut App)>>,
}

impl SegmentedControl {
    /// New control.
    pub fn new(
        id: impl Into<ElementId>,
        segments: impl IntoIterator<Item = impl Into<Segment>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            segments: segments.into_iter().map(Into::into).collect(),
            selected,
            size: ControlSize::Medium,
            full_width: false,
            disabled: false,
            on_change: None,
        }
    }

    /// Size (`xs` … `xl`; `md` matches the web default).
    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    /// Stretch segments to fill the width.
    pub fn full_width(mut self, full: bool) -> Self {
        self.full_width = full;
        self
    }

    /// Disable every segment.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Called with the chosen index.
    pub fn on_change(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

/// Web recipe padding: `[[data-size=…]_&]:px/py-…`.
fn item_padding(size: ControlSize) -> (f32, f32) {
    match size {
        ControlSize::XSmall => (spacing::SMALL, spacing::XXX_SMALL),
        ControlSize::Small => (spacing::MEDIUM, spacing::XX_SMALL),
        ControlSize::Medium => (spacing::MEDIUM, spacing::X_SMALL),
        ControlSize::Large => (spacing::MEDIUM, spacing::MEDIUM),
        ControlSize::XLarge => (spacing::LARGE, spacing::LARGE),
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let c = theme.colors;
        let parent = self.id.clone();
        let probe_state = use_layout_probe(&self.id, window, cx);
        let measured = probe_state.read(cx).relative(self.selected);
        let (px_pad, py_pad) = item_padding(self.size);
        let inset = spacing::XX_SMALL;
        let indicator_bg = if self.disabled {
            c.background_surface_disabled
        } else {
            c.background_primary
        };
        let indicator = measured.map(|b| {
            let left = animate(
                child_id(&self.id, "ind-x"),
                b.left(),
                Motion::INDICATOR,
                window,
                cx,
            );
            let width = animate(
                child_id(&self.id, "ind-w"),
                b.size.width,
                Motion::INDICATOR_WIDTH,
                window,
                cx,
            );
            (left, width)
        });
        let ready = indicator.is_some();
        let focus_ring = theme.focus_ring_color(c.border_focus);
        let show_focus = focus_visible(cx);
        let mut items = Vec::new();
        for (ix, seg) in self.segments.into_iter().enumerate() {
            let selected = ix == self.selected;
            let item_id =
                ElementId::NamedChild(Box::new(child_id(&parent, "seg")), format!("{ix}").into());
            let (state, i) = use_interaction(&item_id, window, cx);
            // Hover recolors only unselected labels (web `itemUnselected`);
            // selected already uses primary, so both share one arm.
            let fg = if self.disabled {
                c.foreground_disabled
            } else if selected || i.hovered {
                c.foreground_primary
            } else {
                c.foreground_secondary
            };
            let fg = animate(child_id(&item_id, "fg"), fg, Motion::FAST, window, cx);
            let handler = self.on_change.clone().filter(|_| !self.disabled);
            let ring = focus_ring.clone();
            items.push(
                div()
                    .id(item_id)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(spacing::XX_SMALL))
                    .when(self.full_width, |d| d.flex_1())
                    .px(px(px_pad))
                    .py(px(py_pad))
                    .rounded_full()
                    .text_style_token(role::CAPTION_LG)
                    .whitespace_nowrap()
                    .text_color(fg)
                    // Pre-measure fallback until the sliding thumb is ready.
                    .when(selected && !ready, |d| d.bg(indicator_bg))
                    .when(!self.disabled, |d| {
                        d.cursor_action()
                            .track_interaction(&state)
                            .tab_index(0)
                            .when(show_focus, |d| d.focus(move |s| s.shadow(ring)))
                    })
                    .when(self.disabled, |d| d.cursor(CursorStyle::OperationNotAllowed))
                    .when_some(seg.icon, |d, icon| {
                        d.child(Icon::new(icon).size(IconSize::XSmall).color(fg))
                    })
                    .child(seg.label)
                    .child(probe(&probe_state, Some(ix)))
                    .when_some(handler, |d, h| d.on_click(move |_, w, cx| h(&ix, w, cx))),
            );
        }
        // Web `inline-flex w-fit`. A column parent (`v_stack` / `section`)
        // stretches children on the cross axis, which would widen the track to
        // the widest sibling. Keep the pill as a row-flex item inside a
        // `flex_none` shell so its width stays the sum of the segments.
        let pill = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .flex_none()
            .when(self.full_width, |d| d.w_full().flex_1())
            .p(px(inset))
            .rounded_full()
            .bg(c.background_surface_hover)
            .overflow_hidden()
            .child(probe(&probe_state, None))
            .when_some(indicator, |d, (left, width)| {
                d.child(
                    div()
                        .absolute()
                        .top(px(inset))
                        .bottom(px(inset))
                        .left(left)
                        .w(width)
                        .rounded_full()
                        .bg(indicator_bg),
                )
            })
            .children(items);
        if self.full_width {
            pill
        } else {
            div()
                .id(child_id(&self.id, "hug"))
                .flex()
                .flex_none()
                .child(pill)
        }
    }
}
