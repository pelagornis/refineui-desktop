//! Floating surface chrome shared by Popover and Tooltip — web
//! `shared/FloatingSurface.tsx` + `shared/floatingOutline.ts`: the panel and
//! its beak (arrow) are **one closed outline** (rounded rect + a triangular
//! beak with a quadratic-rounded tip), filled with the frosted material and
//! stroked with a single hairline, so the beak is seamless with the panel.

use gpui::{Bounds, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, canvas, point, px};

/// Which panel edge carries the beak (opposite of the placement side).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeakSide {
    /// Beak on the top edge, pointing up (panel below its trigger).
    Top,
    /// Beak on the bottom edge, pointing down (panel above its trigger).
    Bottom,
    /// Beak on the left edge, pointing left (panel right of its trigger).
    Left,
    /// Beak on the right edge, pointing right (panel left of its trigger).
    Right,
}

impl BeakSide {
    fn vertical(self) -> bool {
        matches!(self, BeakSide::Top | BeakSide::Bottom)
    }
}

/// Where the beak sits along its edge — web `FloatingBeakAlign`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BeakAlign {
    /// `insetStart + width/2` from the start corner.
    Start,
    /// Centered on the edge.
    #[default]
    Center,
    /// `insetEnd + width/2` from the end corner.
    End,
}

/// Beak geometry (all px) — web `componentSizes.*Beak*`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beak {
    /// Edge carrying the beak.
    pub side: BeakSide,
    /// Placement along the edge.
    pub align: BeakAlign,
    /// Base width.
    pub width: f32,
    /// Protrusion.
    pub height: f32,
    /// Tip rounding (quadratic, measured along each slanted edge).
    pub tip_radius: f32,
    /// Start inset (for [`BeakAlign::Start`]).
    pub inset_start: f32,
    /// End inset (for [`BeakAlign::End`]).
    pub inset_end: f32,
    /// Explicit center along the edge (from the panel's start), e.g. the
    /// trigger's midpoint. Clamped off the corner arcs like the aligned values.
    pub center: Option<f32>,
}

impl Beak {
    /// Tooltip beak: 16×8, tip radius 2, insets `sizeMedium`.
    pub fn tooltip(side: BeakSide, align: BeakAlign) -> Self {
        use refineui_foundation::size::component::*;
        Self {
            side,
            align,
            width: TOOLTIP_BEAK_WIDTH,
            height: TOOLTIP_BEAK_HEIGHT,
            tip_radius: TOOLTIP_BEAK_TIP_RADIUS,
            inset_start: refineui_foundation::spacing::MEDIUM,
            inset_end: refineui_foundation::spacing::MEDIUM,
            center: None,
        }
    }

    /// Popover beak: 24×12, tip radius 4, insets 34 / 30.
    pub fn popover(side: BeakSide, align: BeakAlign) -> Self {
        use refineui_foundation::size::component::*;
        Self {
            side,
            align,
            width: POPOVER_BEAK_WIDTH,
            height: POPOVER_BEAK_HEIGHT,
            tip_radius: POPOVER_BEAK_TIP_RADIUS,
            inset_start: POPOVER_BEAK_INSET_START,
            inset_end: POPOVER_BEAK_INSET_END,
            center: None,
        }
    }

    /// Point the beak at `center` (distance along the edge from the start).
    pub fn with_center(mut self, center: f32) -> Self {
        self.center = Some(center);
        self
    }
}

/// Web `resolveBeakCenter`: clamp the beak off the corner arcs.
pub fn resolve_beak_center(edge: f32, beak: &Beak, radius: f32) -> f32 {
    let half = beak.width / 2.;
    let min = radius + half;
    let max = edge - radius - half;
    if max < min {
        return edge / 2.;
    }
    let wanted = if let Some(c) = beak.center {
        c
    } else {
        match beak.align {
            BeakAlign::Center => edge / 2.,
            BeakAlign::Start => beak.inset_start + half,
            BeakAlign::End => edge - beak.inset_end - half,
        }
    };
    wanted.clamp(min, max)
}

/// Extra canvas inset (top, right, bottom, left) so the beak sits in the shape box.
pub fn beak_insets(beak: Option<&Beak>) -> (f32, f32, f32, f32) {
    match beak {
        Some(b) if b.height > 0. && b.width > 0. => match b.side {
            BeakSide::Top => (b.height, 0., 0., 0.),
            BeakSide::Right => (0., b.height, 0., 0.),
            BeakSide::Bottom => (0., 0., b.height, 0.),
            BeakSide::Left => (0., 0., 0., b.height),
        },
        _ => (0., 0., 0., 0.),
    }
}

fn towards(from: Point<f32>, to: Point<f32>, d: f32) -> Point<f32> {
    let len = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
    if len == 0. {
        return from;
    }
    let t = d / len;
    point(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t)
}

/// Rounded-rect (+ optional beak) outline. `o` is the panel's top-left; a
/// beak protrudes outside the panel box. With no beak this is a plain
/// rounded rect — never feed a zero-width beak into the tip math (lyon
/// panics on NaN `line_to` points).
fn build_outline(
    b: &mut PathBuilder,
    o: Point<Pixels>,
    w: f32,
    h: f32,
    radius: f32,
    beak: Option<&Beak>,
    center: f32,
    inset: f32,
) {
    let (ox, oy) = (f32::from(o.x), f32::from(o.y));
    let p = |q: Point<f32>| point(px(ox + q.x), px(oy + q.y));
    let x0 = inset;
    let y0 = inset;
    let x1 = w - inset;
    let y1 = h - inset;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let r = (radius - inset)
        .min((x1 - x0) / 2.)
        .min((y1 - y0) / 2.)
        .max(0.);
    let beak = beak.filter(|b| b.width > 0. && b.height > 0.);
    let (reach, spread, tip_r, side) = match beak {
        Some(beak) => {
            let half = beak.width / 2.;
            let hypot = (half * half + beak.height * beak.height).sqrt();
            let sin_half = if hypot > 0. { half / hypot } else { 0. };
            let reach = if sin_half > 0. {
                beak.height + inset - inset / sin_half
            } else {
                beak.height
            };
            (
                reach,
                half * reach / beak.height,
                beak.tip_radius,
                Some(beak.side),
            )
        }
        None => (0., 0., 0., None),
    };

    let beak_seg = |b: &mut PathBuilder, first: Point<f32>, tip: Point<f32>, second: Point<f32>| {
        let before = towards(tip, first, tip_r);
        let after = towards(tip, second, tip_r);
        b.line_to(p(first));
        b.line_to(p(before));
        b.curve_to(p(after), p(tip));
        b.line_to(p(second));
    };
    let arc = |b: &mut PathBuilder, to: Point<f32>| {
        if r > 0. {
            b.arc_to(point(px(r), px(r)), px(0.), false, true, p(to));
        } else {
            b.line_to(p(to));
        }
    };

    b.move_to(p(point(x0 + r, y0)));
    if side == Some(BeakSide::Top) {
        beak_seg(
            b,
            point(center - spread, y0),
            point(center, y0 - reach),
            point(center + spread, y0),
        );
    }
    b.line_to(p(point(x1 - r, y0)));
    arc(b, point(x1, y0 + r));
    if side == Some(BeakSide::Right) {
        beak_seg(
            b,
            point(x1, center - spread),
            point(x1 + reach, center),
            point(x1, center + spread),
        );
    }
    b.line_to(p(point(x1, y1 - r)));
    arc(b, point(x1 - r, y1));
    if side == Some(BeakSide::Bottom) {
        beak_seg(
            b,
            point(center + spread, y1),
            point(center, y1 + reach),
            point(center - spread, y1),
        );
    }
    b.line_to(p(point(x0 + r, y1)));
    arc(b, point(x0, y1 - r));
    if side == Some(BeakSide::Left) {
        beak_seg(
            b,
            point(x0, center + spread),
            point(x0 - reach, center),
            point(x0, center - spread),
        );
    }
    b.line_to(p(point(x0, y0 + r)));
    arc(b, point(x0 + r, y0));
    b.close();
}

/// Paint the panel + beak as **one** filled and stroked outline.
///
/// `bounds` is the **shape box** (panel plus the beak protrusion). When a
/// beak is present the canvas is grown by [`beak_insets`] so the path is not
/// clipped and the hairline continues around the arrow with no seam.
pub fn paint_floating_surface(
    bounds: Bounds<Pixels>,
    radius: f32,
    beak: Option<&Beak>,
    fill: Hsla,
    border: Hsla,
    window: &mut gpui::Window,
) {
    paint_outline(bounds, radius, beak, fill, border, true, window)
}

fn panel_in_shape(bounds: Bounds<Pixels>, beak: Option<&Beak>) -> (gpui::Point<Pixels>, f32, f32) {
    let (top, right, bottom, left) = beak_insets(beak);
    let origin = point(bounds.origin.x + px(left), bounds.origin.y + px(top));
    let w = (f32::from(bounds.size.width) - left - right).max(0.);
    let h = (f32::from(bounds.size.height) - top - bottom).max(0.);
    (origin, w, h)
}

fn paint_outline(
    bounds: Bounds<Pixels>,
    radius: f32,
    beak: Option<&Beak>,
    fill: Hsla,
    border: Hsla,
    fill_panel: bool,
    window: &mut gpui::Window,
) {
    let (origin, w, h) = panel_in_shape(bounds, beak);
    let stroke = refineui_foundation::stroke::HAIRLINE;
    let beak = beak.filter(|b| b.width > 0. && b.height > 0.);
    let center = beak.map_or(0., |b| {
        let edge = if b.side.vertical() { w } else { h };
        resolve_beak_center(edge, b, radius)
    });
    if fill_panel {
        // The panel is a path, not a quad: declare its rounded box for the floating silhouette.
        window.mark_floating_surface(
            Bounds::new(origin, gpui::size(px(w), px(h))),
            gpui::Corners::all(px(radius)),
        );
        let mut f = PathBuilder::fill();
        build_outline(&mut f, origin, w, h, radius, beak, center, 0.);
        if let Ok(path) = f.build() {
            window.paint_path(path, fill);
        }
    }
    let mut s = PathBuilder::stroke(px(stroke));
    build_outline(&mut s, origin, w, h, radius, beak, center, stroke / 2.);
    if let Ok(path) = s.build() {
        window.paint_path(path, border);
    }
}

fn position_shape_canvas(canvas: gpui::Canvas<()>, beak: Option<&Beak>) -> gpui::Canvas<()> {
    let (top, right, bottom, left) = beak_insets(beak);
    canvas
        .absolute()
        .top(px(-top))
        .right(px(-right))
        .bottom(px(-bottom))
        .left(px(-left))
}

/// An absolutely positioned layer that paints the floating material (fill +
/// hairline + beak) behind a panel's content. Add it as the panel's **first**
/// child; the panel itself must have no background or border of its own. The
/// canvas extends past the panel by the beak height so the arrow is part of
/// the same shape.
pub fn floating_surface(
    radius: f32,
    beak: Option<Beak>,
    fill: Hsla,
    border: Hsla,
) -> impl IntoElement + Styled {
    position_shape_canvas(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                paint_floating_surface(bounds, radius, beak.as_ref(), fill, border, window)
            },
        ),
        beak.as_ref(),
    )
}

/// Material-aware floating chrome — web `FloatingSurface`:
///
/// * Materials on + beak: one live-blur plate (rounded rect ∪ triangle) +
///   hairline stroke around the combined path. Shadows travel with the blur.
/// * Materials on, no beak: rectangular material plate + stroke.
/// * No materials: opaque fused path fill + stroke.
pub(crate) fn floating_chrome(
    kind: crate::SurfaceKind,
    radius: f32,
    beak: Option<Beak>,
    fill: Hsla,
    border: Hsla,
    shadows: Vec<gpui::BoxShadow>,
    cx: &gpui::App,
) -> (Vec<gpui::AnyElement>, Vec<gpui::BoxShadow>) {
    let beaked = beak.filter(|b| b.width > 0. && b.height > 0.);

    // Hosts with native views above GPUI ask for opaque floating surfaces (see
    // `material::OpaqueFloating`): fused path fill, no live blur.
    let opaque = crate::material::opaque_floating(cx);
    let fill = if opaque {
        Hsla { a: 1.0, ..fill }
    } else {
        fill
    };
    #[cfg(feature = "material")]
    if crate::materials_active(cx) && !opaque {
        if let Some(beak) = beaked {
            let layer = beaked_material_layer(kind, radius, beak, fill, shadows, cx);
            return (
                vec![
                    layer,
                    floating_outline_stroke(radius, Some(beak), border).into_any_element(),
                ],
                Vec::new(),
            );
        }
        let b = crate::material::backing(kind, px(radius), 0., fill, None, shadows, cx);
        let mut layers = Vec::with_capacity(2);
        if let Some(layer) = b.layer {
            layers.push(layer);
            layers.push(floating_outline_stroke(radius, None, border).into_any_element());
        } else {
            layers.push(floating_surface(radius, None, fill, border).into_any_element());
        }
        return (layers, b.shadows);
    }

    let b = crate::material::backing(kind, px(radius), 0., fill, None, shadows, cx);
    (
        vec![floating_surface(radius, beaked, fill, border).into_any_element()],
        b.shadows,
    )
}

/// Hairline only around the combined panel∪beak path. Fill comes from the
/// fused blur plate (web `FloatingSurface` stroke SVG).
#[cfg(feature = "material")]
fn floating_outline_stroke(
    radius: f32,
    beak: Option<Beak>,
    border: Hsla,
) -> impl IntoElement + Styled {
    position_shape_canvas(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                paint_outline_stroke(bounds, radius, beak.as_ref(), border, window);
            },
        ),
        beak.as_ref(),
    )
}

#[cfg(feature = "material")]
fn paint_outline_stroke(
    bounds: Bounds<Pixels>,
    radius: f32,
    beak: Option<&Beak>,
    border: Hsla,
    window: &mut gpui::Window,
) {
    let (origin, w, h) = panel_in_shape(bounds, beak);
    let stroke = refineui_foundation::stroke::HAIRLINE;
    let beak = beak.filter(|b| b.width > 0. && b.height > 0.);
    let center = beak.map_or(0., |b| {
        let edge = if b.side.vertical() { w } else { h };
        resolve_beak_center(edge, b, radius)
    });
    let mut s = PathBuilder::stroke(px(stroke));
    build_outline(&mut s, origin, w, h, radius, beak, center, stroke / 2.);
    if let Ok(path) = s.build() {
        window.paint_path(path, border);
    }
}

#[cfg(feature = "material")]
fn blur_beak_side(side: BeakSide) -> gpui::BackdropBlurBeakSide {
    match side {
        BeakSide::Top => gpui::BackdropBlurBeakSide::Top,
        BeakSide::Right => gpui::BackdropBlurBeakSide::Right,
        BeakSide::Bottom => gpui::BackdropBlurBeakSide::Bottom,
        BeakSide::Left => gpui::BackdropBlurBeakSide::Left,
    }
}

/// Live-blur plate whose coverage is the rounded panel **union** the beak —
/// web `FloatingSurface`: one `backdrop-filter` clipped by an SVG mask of the
/// combined outline, so the arrow frosts the same backdrop as the body.
#[cfg(feature = "material")]
fn beaked_material_layer(
    kind: crate::SurfaceKind,
    radius: f32,
    beak: Beak,
    fill: Hsla,
    shadows: Vec<gpui::BoxShadow>,
    cx: &gpui::App,
) -> gpui::AnyElement {
    use gpui::{BackdropBlurBeak, BackdropBlurStyle, IntoElement, size};
    // Match web FloatingSurface: frosted fill + blur, no extra rim lighting
    // on the beak (rrect normals would light the arrow wrong).
    let material = crate::material::material(kind, cx)
        .radius(px(radius))
        .border(None)
        .border_width(px(0.))
        .lighting(refineui_material::Lighting::NONE)
        .shadows(shadows)
        .fallback(fill);
    let style_base = material.backdrop_style();
    let blur_on = material.blur > px(0.);
    position_shape_canvas(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let (origin, w, h) = panel_in_shape(bounds, Some(&beak));
                if w <= 0. || h <= 0. {
                    return;
                }
                if blur_on {
                    let edge = if beak.side.vertical() { w } else { h };
                    let center = resolve_beak_center(edge, &beak, radius);
                    let mut style: BackdropBlurStyle = style_base;
                    style.beak = Some(BackdropBlurBeak {
                        side: blur_beak_side(beak.side),
                        width: px(beak.width),
                        height: px(beak.height),
                        center: px(center),
                        tip_radius: px(beak.tip_radius),
                    });
                    // paint_backdrop_blur expands its own content_mask for the
                    // beak; with_content_mask only intersects and cannot grow.
                    window.paint_backdrop_blur(Bounds::new(origin, size(px(w), px(h))), style);
                } else {
                    // DirectX / reduced transparency: opaque fused outline.
                    paint_floating_surface(
                        bounds,
                        radius,
                        Some(&beak),
                        fill,
                        gpui::transparent_black(),
                        window,
                    );
                }
            },
        ),
        Some(&beak),
    )
    .into_any_element()
}
