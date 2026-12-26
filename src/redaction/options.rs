//! Public configuration and reporting types for destructive redaction
//! (#231, feature plan §5.1).
//!
//! These cross every binding surface, so they follow the workspace rule
//! for public option/report types: `#[non_exhaustive]` + `Default` so a
//! later field is non-breaking. They carry no logic (SRP) — the engine
//! consumes [`RedactionOptions`] and produces a [`RedactionReport`].

use super::region::DEFAULT_EDGE_PADDING;

/// Options controlling a destructive redaction / sanitization pass.
///
/// Defaults are *safe*: metadata, JavaScript and embedded files are
/// scrubbed, and an opaque overlay is drawn even
/// when the source `/Redact` annotation had no `/IC` (a transparent
/// "removed" area is visually confusing and risks operator error —
/// feature plan §4.2 step 4).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct RedactionOptions {
    /// Scrub document/XMP/image metadata (`/Info`, `/Metadata`). Default `true`.
    pub scrub_metadata: bool,
    /// Remove document/field JavaScript and `/OpenAction`/`/AA`.
    /// Default `true`.
    pub remove_javascript: bool,
    /// Remove `/EmbeddedFiles`, file annotations and `/AF` arrays.
    /// Default `true`.
    pub remove_embedded_files: bool,
    // ── pdf_manipulator patch: a sanitize removes what each category names and nothing else ──
    /// Remove the private data programs keep in the file (`/PieceInfo`).
    /// Default `true`.
    pub remove_application_data: bool,
    /// Remove sound, movie, screen, rich media and 3D content with the actions
    /// that play it. Default `true`.
    pub remove_multimedia: bool,
    /// Remove the actions that open a web or mail address. Default `false`.
    pub remove_web_links: bool,
    /// Remove the actions that open another file or a program, or send or read
    /// data outside the document. Default `false`.
    pub remove_external_actions: bool,
    // ── end pdf_manipulator patch ──
    /// Minimum region edge padding in points. Default
    /// [`DEFAULT_EDGE_PADDING`]; the effective padding is
    /// `max(this, 0.02 * region_height)` (feature plan §4.1).
    pub edge_padding: f32,
    /// Overlay fill when the source has no `/IC` (DeviceRGB).
    /// Default `[0.0, 0.0, 0.0]` (black).
    pub default_fill: [f32; 3],
    /// Draw a solid overlay even when no `/IC` was supplied.
    /// Default `true`.
    pub draw_overlay_when_no_ic: bool,
}

impl Default for RedactionOptions {
    fn default() -> Self {
        Self {
            scrub_metadata: true,
            remove_javascript: true,
            remove_embedded_files: true,
            // ── pdf_manipulator patch: a sanitize removes what each category names and nothing else ──
            remove_application_data: true,
            remove_multimedia: true,
            remove_web_links: false,
            remove_external_actions: false,
            // ── end pdf_manipulator patch ──
            edge_padding: DEFAULT_EDGE_PADDING,
            default_fill: [0.0, 0.0, 0.0],
            draw_overlay_when_no_ic: true,
        }
    }
}

/// What a redaction pass actually removed — returned to every binding so
/// callers can assert the redaction did real work (feature plan §5.1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct RedactionReport {
    /// Number of regions applied.
    pub regions: usize,
    /// Glyphs physically removed from content streams.
    pub glyphs_removed: usize,
    /// Images whose covered pixels were overwritten and re-encoded.
    pub images_modified: usize,
    /// Images deleted entirely (fully covered).
    pub images_removed: usize,
    /// Paints dropped or geometry-clipped: paths, mesh `sh` paints and form
    /// `Do`s under a region.
    pub paths_pruned: usize,
    /// Shared XObjects/patterns/Type3 fonts cloned-and-specialized.
    pub xobjects_specialized: usize,
    /// Count of removed top-level objects. For destructive redaction
    /// this is annotations dropped (`/Redact` and overlapping markup).
    /// `RedactionReport` is also the return type of
    /// [`crate::editor::DocumentEditor::sanitize_document`], where this
    /// instead counts the sanitized document-level roots that were
    /// stripped (`/Info`, catalog XMP `/Metadata`, document JavaScript,
    /// `/Names/EmbeddedFiles`) — i.e. "top-level items removed", not
    /// necessarily annotations. Treat it as a did-work signal, not an
    /// annotation-specific metric, when consuming a sanitize report.
    pub annotations_removed: usize,
    /// Fonts whose `/Widths`/`/ToUnicode` were scrubbed.
    pub fonts_scrubbed: usize,
    /// Total bytes removed from the document (best-effort estimate).
    pub bytes_removed: u64,
    // ── pdf_manipulator patch: the places a redaction leaves ──
    /// The document has bookmarks.
    pub has_bookmarks: bool,
    /// The document has an XMP packet, or an `/Info` entry other than who made
    /// the file and when.
    pub has_metadata: bool,
    /// The document lists attached files.
    pub has_attachments: bool,
    /// A form field that is left has a text value.
    pub has_form_values: bool,
    /// The document has a page that is in no page tree: a template that a
    /// script can show.
    pub has_hidden_pages: bool,
    // ── end pdf_manipulator patch ──
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_options_are_safe() {
        let o = RedactionOptions::default();
        assert!(o.scrub_metadata);
        assert!(o.remove_javascript);
        assert!(o.remove_embedded_files);
        assert_eq!(o.edge_padding, DEFAULT_EDGE_PADDING);
        assert_eq!(o.default_fill, [0.0, 0.0, 0.0]);
        assert!(o.draw_overlay_when_no_ic);
    }

    #[test]
    fn report_default_is_all_zero() {
        let r = RedactionReport::default();
        assert_eq!(r, RedactionReport::default());
        assert_eq!(r.regions, 0);
        assert_eq!(r.glyphs_removed, 0);
        assert_eq!(r.images_modified, 0);
        assert_eq!(r.images_removed, 0);
        assert_eq!(r.paths_pruned, 0);
        assert_eq!(r.xobjects_specialized, 0);
        assert_eq!(r.annotations_removed, 0);
        assert_eq!(r.fonts_scrubbed, 0);
        assert_eq!(r.bytes_removed, 0);
    }

    #[test]
    fn options_overridable_field_by_field() {
        let o = RedactionOptions {
            scrub_metadata: false,
            edge_padding: 3.0,
            ..RedactionOptions::default()
        };
        assert!(!o.scrub_metadata);
        assert_eq!(o.edge_padding, 3.0);
        // untouched fields keep safe defaults
        assert!(o.remove_javascript);
        assert!(o.draw_overlay_when_no_ic);
    }
}
