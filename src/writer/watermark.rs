//! Watermark annotations for PDF generation.
//!
//! This module provides support for Watermark annotations per PDF spec Section 12.5.6.22.
//! Watermark annotations are used to represent graphics that should appear as part
//! of the page content, but are defined as annotations for flexibility.
//!
//! # Features
//!
//! - Text-based watermarks with customizable font, size, color
//! - Rotation support for diagonal watermarks
//! - Opacity control for transparency
//! - FixedPrint mode for print-only or screen-only watermarks
//!
//! # Example
//!
//! ```ignore
//! use pdf_oxide::writer::WatermarkAnnotation;
//! use pdf_oxide::geometry::Rect;
//!
//! // Create a diagonal "CONFIDENTIAL" watermark
//! let watermark = WatermarkAnnotation::new("CONFIDENTIAL")
//!     .with_rect(Rect::new(100.0, 300.0, 400.0, 200.0))
//!     .with_rotation(45.0)
//!     .with_opacity(0.3)
//!     .with_color(0.8, 0.0, 0.0)
//!     .with_font("Helvetica", 48.0);
//!
//! // Create a print-only watermark
//! let print_only = WatermarkAnnotation::new("DRAFT")
//!     .with_rect(rect)
//!     .fixed_print(true);
//! ```

use crate::annotation_types::AnnotationFlags;
use crate::geometry::Rect;
use crate::object::{Object, ObjectRef};
use std::collections::HashMap;

// ── pdf_manipulator patch: a watermark's text the standard font cannot encode is drawn with the executor's fonts ──
use super::content_stream::ContentStreamOp;

use super::routed_field::RoutedStream;
// ── end pdf_manipulator patch ──

/// A Watermark annotation per PDF spec Section 12.5.6.22.
///
/// Watermark annotations display text or graphics intended to appear
/// as page background content. They support:
/// - Custom text with font and size
/// - Rotation for diagonal placement
/// - Transparency via opacity
/// - FixedPrint for print-only behavior
#[derive(Debug, Clone)]
pub struct WatermarkAnnotation {
    /// The watermark text
    text: String,
    /// Bounding rectangle
    rect: Rect,
    /// Opacity (0.0 = transparent, 1.0 = opaque)
    opacity: f32,
    /// Rotation angle in degrees (counter-clockwise)
    rotation: f32,
    /// Font name
    font_name: String,
    /// Font size in points
    font_size: f32,
    /// Text color (RGB, 0.0-1.0)
    color: (f32, f32, f32),
    /// FixedPrint dictionary settings
    fixed_print: Option<FixedPrintSettings>,
    /// Annotation flags
    flags: AnnotationFlags,
    /// Contents/comment
    contents: Option<String>,
    // ── pdf_manipulator patch: the routed appearance of text the standard font lacks ──
    routed: Option<RoutedStream>,
    // ── end pdf_manipulator patch ──
}

/// Settings for FixedPrint behavior.
///
/// FixedPrint controls how the watermark appears when printing vs on screen.
#[derive(Debug, Clone)]
pub struct FixedPrintSettings {
    /// Horizontal translation in default user space units
    pub h: f32,
    /// Vertical translation in default user space units
    pub v: f32,
}

impl Default for FixedPrintSettings {
    fn default() -> Self {
        Self { h: 0.0, v: 0.0 }
    }
}

impl Default for WatermarkAnnotation {
    fn default() -> Self {
        Self {
            text: String::new(),
            rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            opacity: 0.3,
            rotation: 0.0,
            font_name: "Helvetica".to_string(),
            font_size: 48.0,
            color: (0.5, 0.5, 0.5), // Gray
            fixed_print: None,
            flags: AnnotationFlags::new(AnnotationFlags::PRINT | AnnotationFlags::READ_ONLY),
            contents: None,
            routed: None,
        }
    }
}

impl WatermarkAnnotation {
    /// Create a new watermark annotation with the given text.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    /// Create a "CONFIDENTIAL" watermark with default styling.
    pub fn confidential() -> Self {
        Self::new("CONFIDENTIAL")
            .with_color(0.8, 0.0, 0.0)
            .with_rotation(45.0)
    }

    /// Create a "DRAFT" watermark with default styling.
    pub fn draft() -> Self {
        Self::new("DRAFT")
            .with_color(0.5, 0.5, 0.5)
            .with_rotation(45.0)
    }

    /// Create a "SAMPLE" watermark with default styling.
    pub fn sample() -> Self {
        Self::new("SAMPLE")
            .with_color(0.0, 0.5, 0.0)
            .with_rotation(45.0)
    }

    /// Create a "DO NOT COPY" watermark with default styling.
    pub fn do_not_copy() -> Self {
        Self::new("DO NOT COPY")
            .with_color(0.8, 0.0, 0.0)
            .with_rotation(45.0)
    }

    /// Set the bounding rectangle for the watermark.
    pub fn with_rect(mut self, rect: Rect) -> Self {
        self.rect = rect;
        self
    }

    /// Set the opacity (0.0 = transparent, 1.0 = opaque).
    ///
    /// Default is 0.3 for a subtle watermark effect.
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    /// Set the rotation angle in degrees (counter-clockwise).
    ///
    /// Common values: 45.0 for diagonal, 0.0 for horizontal.
    pub fn with_rotation(mut self, degrees: f32) -> Self {
        self.rotation = degrees;
        self
    }

    /// Set the font name and size.
    pub fn with_font(mut self, name: impl Into<String>, size: f32) -> Self {
        self.font_name = name.into();
        self.font_size = size;
        self
    }

    /// Set the text color (RGB, 0.0-1.0).
    pub fn with_color(mut self, r: f32, g: f32, b: f32) -> Self {
        self.color = (r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
        self
    }

    /// Enable FixedPrint mode for print-only watermarks.
    ///
    /// When enabled, the watermark appears only when printing,
    /// not on screen display.
    pub fn fixed_print(mut self, enabled: bool) -> Self {
        if enabled {
            self.fixed_print = Some(FixedPrintSettings::default());
        } else {
            self.fixed_print = None;
        }
        self
    }

    /// Set FixedPrint with custom translation.
    pub fn with_fixed_print(mut self, h: f32, v: f32) -> Self {
        self.fixed_print = Some(FixedPrintSettings { h, v });
        self
    }

    /// Set the annotation flags.
    pub fn with_flags(mut self, flags: AnnotationFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Set contents/comment for the annotation.
    pub fn with_contents(mut self, contents: impl Into<String>) -> Self {
        self.contents = Some(contents.into());
        self
    }

    /// Get the watermark text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Get the bounding rectangle.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    // ── pdf_manipulator patch: a watermark's text the standard font cannot encode is drawn with the executor's fonts ──
    /// Whether the text needs a face the standard font does not have.
    pub(crate) fn needs_fallback(&self) -> bool {
        crate::host::builder_fonts::needs_fallback(&self.text)
    }

    /// The operations of the appearance stream, text last as a `ShowText`.
    fn appearance_operations(&self) -> Vec<ContentStreamOp> {
        let mut operations = vec![ContentStreamOp::Raw("q".to_string())];
        if self.opacity < 1.0 {
            operations.push(ContentStreamOp::Raw("/GS0 gs".to_string()));
        }
        let cx = self.rect.width / 2.0;
        let cy = self.rect.height / 2.0;
        if self.rotation != 0.0 {
            let rad = self.rotation.to_radians();
            let (sin_r, cos_r) = (rad.sin(), rad.cos());
            operations.push(ContentStreamOp::Raw(format!("1 0 0 1 {} {} cm", cx, cy)));
            operations.push(ContentStreamOp::Raw(format!("{:.6} {:.6} {:.6} {:.6} 0 0 cm", cos_r, sin_r, -sin_r, cos_r)));
            operations.push(ContentStreamOp::Raw(format!("1 0 0 1 {} {} cm", -cx, -cy)));
        }
        operations.push(ContentStreamOp::BeginText);
        operations.push(ContentStreamOp::SetFont("F1".to_string(), self.font_size));
        operations.push(ContentStreamOp::Raw(format!("{:.3} {:.3} {:.3} rg", self.color.0, self.color.1, self.color.2)));
        // Centred by the width of the text in the faces that draw it.
        let width = crate::host::builder_fonts::text_width(&self.text, &self.font_name, self.font_size);
        let text_x = ((self.rect.width - width) / 2.0).max(0.0);
        let text_y = ((self.rect.height - self.font_size) / 2.0).max(0.0);
        // Two decimals: a page that repeats the mark pays for every digit.
        let hundredths = |v: f32| (v * 100.0).round() / 100.0;
        operations.push(ContentStreamOp::MoveText(hundredths(text_x), hundredths(text_y)));
        operations.push(ContentStreamOp::ShowText(self.text.clone()));
        operations.push(ContentStreamOp::EndText);
        operations.push(ContentStreamOp::Raw("Q".to_string()));
        operations
    }

    /// The box of the appearance, relative to the rectangle's corner: the
    /// rectangle and the text, turned, so that text wider or taller than the
    /// box its position names is not cut at its edge.
    fn extent(&self) -> [f32; 4] {
        let (width, height) = (self.rect.width, self.rect.height);
        let text_width = crate::host::builder_fonts::text_width(&self.text, &self.font_name, self.font_size);
        let x = ((width - text_width) / 2.0).max(0.0);
        let y = ((height - self.font_size) / 2.0).max(0.0);
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let (cx, cy) = (width / 2.0, height / 2.0);
        let mut extent = [0.0, 0.0, width, height];
        // Descenders reach below the baseline, ascenders up to the size.
        for (px, py) in [
            (x, y - 0.3 * self.font_size),
            (x + text_width, y - 0.3 * self.font_size),
            (x, y + self.font_size),
            (x + text_width, y + self.font_size),
        ] {
            let (dx, dy) = (px - cx, py - cy);
            let (tx, ty) = (cx + cos * dx - sin * dy, cy + sin * dx + cos * dy);
            extent = [extent[0].min(tx), extent[1].min(ty), extent[2].max(tx), extent[3].max(ty)];
        }
        extent
    }

    /// Routes the appearance's text to embedded fonts, before the fonts are
    /// subset: each run records the glyphs it uses.
    pub(crate) fn route(
        &mut self,
        router: &crate::host::builder_fonts::Router,
        register: &mut dyn FnMut(usize, &str) -> crate::error::Result<(String, Vec<u16>)>,
    ) -> crate::error::Result<()> {
        let operations = router.route(self.appearance_operations(), register)?;
        self.routed = Some(RoutedStream::new(operations));
        Ok(())
    }

    /// Serializes the routed appearance with the subset fonts' remappers, and
    /// keeps the font objects its resources must name.
    pub(crate) fn finalize(
        &mut self,
        remappers: &HashMap<String, crate::fonts::GlyphRemapper>,
        font_resources: &HashMap<String, Object>,
    ) -> crate::error::Result<()> {
        let Some(routed) = self.routed.as_mut() else { return Ok(()) };
        routed.finalize(remappers, font_resources)?;
        // The content is written: the operations it was written from are not
        // read again, and a mark copied to every page would keep them.
        routed.operations = Vec::new();
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    /// The content of the appearance: the routed one when the text needed
    /// embedded faces, else the operations written for the standard font,
    /// whose text is encoded as WinAnsi.
    fn build_appearance_stream(&self) -> Vec<u8> {
        // ── pdf_manipulator patch: one appearance, encoded as the font reads it ──
        if let Some(content) = self.routed.as_ref().and_then(|r| r.content.as_ref()) {
            return content.clone();
        }
        let mut plain = RoutedStream::new(self.appearance_operations());
        // Writing to memory cannot fail.
        let _ = plain.finalize(&HashMap::new(), &HashMap::new());
        plain.content.unwrap_or_default()
        // ── end pdf_manipulator patch ──
    }

    /// The appearance as a form XObject: its box, the content and the
    /// resources the content names.
    pub(crate) fn appearance_form(&self) -> Object {
        // Appearance stream
        let ap_stream = self.build_appearance_stream();
        let ap_stream_len = ap_stream.len();

        let mut ap_stream_dict = HashMap::new();
        ap_stream_dict.insert("Type".to_string(), Object::Name("XObject".to_string()));
        ap_stream_dict.insert("Subtype".to_string(), Object::Name("Form".to_string()));
        ap_stream_dict.insert(
            "BBox".to_string(),
            Object::Array(self.extent().iter().map(|&v| Object::Real(f64::from(v))).collect()),
        );
        ap_stream_dict.insert("Length".to_string(), Object::Integer(ap_stream_len as i64));

        // Resources for appearance stream
        let mut resources = HashMap::new();

        // Font resource
        let mut font_dict = HashMap::new();
        let mut f1 = HashMap::new();
        f1.insert("Type".to_string(), Object::Name("Font".to_string()));
        f1.insert("Subtype".to_string(), Object::Name("Type1".to_string()));
        f1.insert("BaseFont".to_string(), Object::Name(self.font_name.clone()));
        // ── pdf_manipulator patch: the text above is WinAnsi; the two symbol fonts keep their own ──
        // Only a character the standard encoding reads otherwise needs it.
        let reads_otherwise = self.text.chars().any(|c| !c.is_ascii() || c == '\'' || c == '`');
        if reads_otherwise && !matches!(self.font_name.as_str(), "Symbol" | "ZapfDingbats") {
            f1.insert("Encoding".to_string(), Object::Name("WinAnsiEncoding".to_string()));
        }
        // ── end pdf_manipulator patch ──
        font_dict.insert("F1".to_string(), Object::Dictionary(f1));
        // ── pdf_manipulator patch: the embedded fonts a routed appearance shows ──
        if let Some(routed) = self.routed.as_ref() {
            for (name, font) in &routed.fonts {
                font_dict.insert(name.clone(), font.clone());
            }
        }
        // ── end pdf_manipulator patch ──
        resources.insert("Font".to_string(), Object::Dictionary(font_dict));

        // ExtGState for opacity
        if self.opacity < 1.0 {
            let mut gs_dict = HashMap::new();
            let mut gs0 = HashMap::new();
            gs0.insert("Type".to_string(), Object::Name("ExtGState".to_string()));
            gs0.insert("CA".to_string(), Object::Real(self.opacity as f64));
            gs0.insert("ca".to_string(), Object::Real(self.opacity as f64));
            gs_dict.insert("GS0".to_string(), Object::Dictionary(gs0));
            resources.insert("ExtGState".to_string(), Object::Dictionary(gs_dict));
        }

        ap_stream_dict.insert("Resources".to_string(), Object::Dictionary(resources));

        // ── pdf_manipulator patch: stream bodies are StreamBody ──
        Object::stream(ap_stream_dict, bytes::Bytes::from(ap_stream))
        // ── end pdf_manipulator patch ──
    }

    /// Build the annotation dictionary for PDF output.
    pub fn build(&self, page_ref: ObjectRef) -> HashMap<String, Object> {
        let mut dict = HashMap::new();

        // Required entries
        dict.insert("Type".to_string(), Object::Name("Annot".to_string()));
        dict.insert("Subtype".to_string(), Object::Name("Watermark".to_string()));

        // Page reference
        dict.insert("P".to_string(), Object::Reference(page_ref));

        // Rectangle
        // The appearance's box, placed at the rectangle's corner, so that the
        // viewer maps the one onto the other without scaling.
        let [x0, y0, x1, y1] = self.extent();
        dict.insert(
            "Rect".to_string(),
            Object::Array(
                [self.rect.x + x0, self.rect.y + y0, self.rect.x + x1, self.rect.y + y1]
                    .iter()
                    .map(|&v| Object::Real(f64::from(v)))
                    .collect(),
            ),
        );

        // Flags
        let flags = self.flags.bits();
        if flags != 0 {
            dict.insert("F".to_string(), Object::Integer(flags as i64));
        }

        // Contents
        if let Some(ref contents) = self.contents {
            dict.insert("Contents".to_string(), Object::text_string(contents));
        }

        // FixedPrint dictionary
        if let Some(ref fp) = self.fixed_print {
            let mut fp_dict = HashMap::new();
            fp_dict.insert("Type".to_string(), Object::Name("FixedPrint".to_string()));
            fp_dict.insert("H".to_string(), Object::Real(fp.h as f64));
            fp_dict.insert("V".to_string(), Object::Real(fp.v as f64));
            dict.insert("FixedPrint".to_string(), Object::Dictionary(fp_dict));
        }

        // Create appearance dictionary with Normal state
        let mut ap_dict = HashMap::new();
        ap_dict.insert("N".to_string(), self.appearance_form());

        dict.insert("AP".to_string(), Object::Dictionary(ap_dict));

        dict
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_watermark_new() {
        let wm = WatermarkAnnotation::new("TEST");
        assert_eq!(wm.text(), "TEST");
        assert_eq!(wm.opacity, 0.3);
        assert_eq!(wm.rotation, 0.0);
    }

    #[test]
    fn test_watermark_confidential() {
        let wm = WatermarkAnnotation::confidential();
        assert_eq!(wm.text(), "CONFIDENTIAL");
        assert_eq!(wm.rotation, 45.0);
        assert_eq!(wm.color, (0.8, 0.0, 0.0));
    }

    #[test]
    fn test_watermark_with_settings() {
        let wm = WatermarkAnnotation::new("DRAFT")
            .with_rect(Rect::new(100.0, 200.0, 400.0, 200.0))
            .with_opacity(0.5)
            .with_rotation(30.0)
            .with_font("Courier", 36.0)
            .with_color(0.0, 0.0, 1.0);

        assert_eq!(wm.opacity, 0.5);
        assert_eq!(wm.rotation, 30.0);
        assert_eq!(wm.font_name, "Courier");
        assert_eq!(wm.font_size, 36.0);
        assert_eq!(wm.color, (0.0, 0.0, 1.0));
    }

    #[test]
    fn test_watermark_fixed_print() {
        let wm = WatermarkAnnotation::new("PRINT ONLY").fixed_print(true);
        assert!(wm.fixed_print.is_some());

        let wm2 = WatermarkAnnotation::new("NO PRINT").fixed_print(false);
        assert!(wm2.fixed_print.is_none());
    }

    #[test]
    fn test_watermark_build() {
        let wm = WatermarkAnnotation::new("TEST").with_rect(Rect::new(100.0, 200.0, 300.0, 100.0));

        let page_ref = ObjectRef::new(5, 0);
        let dict = wm.build(page_ref);

        assert!(dict.contains_key("Type"));
        assert!(dict.contains_key("Subtype"));
        assert!(dict.contains_key("Rect"));
        assert!(dict.contains_key("AP"));

        if let Some(Object::Name(subtype)) = dict.get("Subtype") {
            assert_eq!(subtype, "Watermark");
        }
    }

    #[test]
    fn test_watermark_with_fixed_print_build() {
        let wm = WatermarkAnnotation::new("PRINT ONLY")
            .with_rect(Rect::new(0.0, 0.0, 612.0, 792.0))
            .with_fixed_print(10.0, 20.0);

        let page_ref = ObjectRef::new(5, 0);
        let dict = wm.build(page_ref);

        assert!(dict.contains_key("FixedPrint"));

        if let Some(Object::Dictionary(fp)) = dict.get("FixedPrint") {
            assert!(fp.contains_key("H"));
            assert!(fp.contains_key("V"));
        }
    }

    #[test]
    fn test_opacity_clamping() {
        let wm1 = WatermarkAnnotation::new("TEST").with_opacity(-0.5);
        assert_eq!(wm1.opacity, 0.0);

        let wm2 = WatermarkAnnotation::new("TEST").with_opacity(1.5);
        assert_eq!(wm2.opacity, 1.0);
    }
}
