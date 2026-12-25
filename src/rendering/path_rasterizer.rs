//! Path rasterizer - renders PDF paths using tiny-skia.

use super::{
    create_fill_paint, create_stroke_paint, guarded_fill_path, guarded_stroke_path,
    paint_with_nonsep_blend, pdf_blend_mode_is_nonseparable, stroke_of,
};
use crate::content::GraphicsState;
use tiny_skia::{FillRule, Path, Pixmap, Transform};

/// Rasterizer for PDF path operations.
pub struct PathRasterizer {
    // Could hold caches, state, etc.
}

impl PathRasterizer {
    /// Create a new path rasterizer.
    pub fn new() -> Self {
        Self {}
    }

    /// Fill a path with the current fill color.
    #[allow(dead_code)]
    pub fn fill_path(
        &self,
        pixmap: &mut Pixmap,
        path: &Path,
        transform: Transform,
        gs: &GraphicsState,
        fill_rule: FillRule,
    ) {
        let paint = create_fill_paint(gs, &gs.blend_mode);
        guarded_fill_path(pixmap, path, &paint, fill_rule, transform, None);
    }

    /// Stroke a path with the current stroke color and line style.
    #[allow(dead_code)]
    pub fn stroke_path(
        &self,
        pixmap: &mut Pixmap,
        path: &Path,
        transform: Transform,
        gs: &GraphicsState,
    ) {
        let paint = create_stroke_paint(gs, &gs.blend_mode);

        let stroke = stroke_of(gs);

        guarded_stroke_path(pixmap, path, &paint, &stroke, transform, None);
    }

    /// Fill a path with optional clip mask.
    pub fn fill_path_clipped(
        &self,
        pixmap: &mut Pixmap,
        path: &tiny_skia::Path,
        transform: Transform,
        gs: &GraphicsState,
        fill_rule: FillRule,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        // NOTE: do NOT compute `path.clone().transform(transform)` here just for
        // logging. Vector figures (scatter / contour plots embedded as Form
        // XObjects) trigger this path tens of thousands of times per page, and
        // cloning + retransforming the path on every call dominated the render
        // time on vector-heavy PDFs (~240 s/page → seconds). Bounds are cheap;
        // pixel_bounds are computed only when the debug log level is active.
        if log::log_enabled!(log::Level::Debug) {
            let bounds = path.bounds();
            let pixel_bounds = path.clone().transform(transform).map(|p| p.bounds());
            log::debug!(
                "PathRasterizer::fill_path: color={:?}, alpha={}, bounds={:?}, pixel_bounds={:?}",
                gs.fill_color_rgb,
                gs.fill_alpha,
                bounds,
                pixel_bounds
            );
        }

        // §11.3.5.3 non-separable blend modes have no native tiny_skia
        // counterpart. Route through the out-of-band path: render with
        // Normal blending into a scratch pixmap, then per-pixel compose
        // into the destination via HSL/HSY algorithm.
        if let Some(mode) = pdf_blend_mode_is_nonseparable(&gs.blend_mode) {
            let paint = create_fill_paint(gs, "Normal");
            paint_with_nonsep_blend(pixmap, mode, |scratch| {
                guarded_fill_path(scratch, path, &paint, fill_rule, transform, clip_mask);
            });
            return;
        }

        let paint = create_fill_paint(gs, &gs.blend_mode);
        guarded_fill_path(pixmap, path, &paint, fill_rule, transform, clip_mask);
    }

    /// Stroke a path with optional clip mask.
    pub fn stroke_path_clipped(
        &self,
        pixmap: &mut Pixmap,
        path: &Path,
        transform: Transform,
        gs: &GraphicsState,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        // See fill_path_clipped: skip the expensive transformed-bounds compute
        // unless debug logging is enabled.
        if log::log_enabled!(log::Level::Debug) {
            let bounds = path.bounds();
            let pixel_bounds = path.clone().transform(transform).map(|p| p.bounds());
            log::debug!(
                "PathRasterizer::stroke_path: color={:?}, alpha={}, bounds={:?}, pixel_bounds={:?}",
                gs.stroke_color_rgb,
                gs.stroke_alpha,
                bounds,
                pixel_bounds
            );
        }

        let stroke = stroke_of(gs);

        // §11.3.5.3 non-separable blend modes go through the
        // out-of-band scratch + HSL/HSY compose path.
        if let Some(mode) = pdf_blend_mode_is_nonseparable(&gs.blend_mode) {
            let paint = create_stroke_paint(gs, "Normal");
            paint_with_nonsep_blend(pixmap, mode, |scratch| {
                guarded_stroke_path(scratch, path, &paint, &stroke, transform, clip_mask);
            });
            return;
        }

        let paint = create_stroke_paint(gs, &gs.blend_mode);
        guarded_stroke_path(pixmap, path, &paint, &stroke, transform, clip_mask);
    }
}

impl Default for PathRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_path_rasterizer_new() {
        let _ = PathRasterizer::new();
    }
}
