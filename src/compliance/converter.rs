//! PDF/A conversion functionality.
//!
//! This module provides the ability to convert PDF documents to PDF/A compliance.
//!
//! ## Overview
//!
//! PDF/A conversion involves:
//! - Validating current compliance state
//! - Embedding all fonts
//! - Adding required XMP metadata
//! - Setting output intent with ICC profile
//! - Removing prohibited features (JavaScript, encryption, etc.)
//! - Flattening transparency (for PDF/A-1)
//!
//! ## Example
//!
//! ```ignore
//! use pdf_oxide::api::Pdf;
//! use pdf_oxide::compliance::{PdfAConverter, PdfALevel};
//!
//! let mut pdf = Pdf::open("document.pdf")?;
//! let converter = PdfAConverter::new(PdfALevel::A2b);
//! let result = converter.convert(&mut pdf)?;
//!
//! if result.success {
//!     pdf.save("document_pdfa.pdf")?;
//! }
//! ```
//!
//! ## Standards Reference
//!
//! - ISO 19005-1:2005 (PDF/A-1)
//! - ISO 19005-2:2011 (PDF/A-2)
//! - ISO 19005-3:2012 (PDF/A-3)

use super::types::{ComplianceError, ErrorCode, PdfALevel, ValidationResult};
use super::PdfAValidator;
use crate::document::PdfDocument;
use crate::editor::DocumentEditor;
use crate::error::Result;
use crate::object::{Object, ObjectRef};

// ── pdf_manipulator patch: the codes the contents draw, read once per conversion ──
/// Not read yet, or the codes each font object is shown with, or `None` when a
/// content could not be followed to its end.
type DrawnCodes = Option<Option<std::collections::HashMap<u32, crate::host::font_subset::CodeSet>>>;
// ── end pdf_manipulator patch ──

// ── pdf_manipulator patch: one walk over the document serves the conversion ──
/// The font objects of a document by their `/BaseFont`, each name's in the
/// order the pages list them.
#[cfg(feature = "rendering")]
type FontObjects = std::collections::HashMap<String, Vec<(FontAt, std::collections::HashMap<String, Object>)>>;

/// Where a font dictionary the conversion gives a program is.
#[cfg(feature = "rendering")]
#[derive(Clone)]
enum FontAt {
    /// An object of its own.
    Object(u32),
    /// Written inline in its resources, at `at`; `codes` are the codes the
    /// contents show with it.
    Inline { at: crate::host::pdfa_graphics::Loc, codes: crate::host::font_subset::CodeSet },
}

/// Puts `font` where `at` says: in place of its object, or as an object of its
/// own that the resources it was written in now name.
#[cfg(feature = "rendering")]
fn place_font(editor: &mut DocumentEditor, at: &FontAt, font: Object) -> Result<()> {
    use crate::host::pdfa_graphics::{apply, Edit, Key, Loc, Patch};
    let at = match at {
        FontAt::Object(id) => {
            editor.insert_modified(*id, font);
            return Ok(());
        },
        FontAt::Inline { at, .. } => at,
    };
    let Some((Key::Name(name), path)) = at.path.split_last() else {
        return Err(crate::error::Error::InvalidPdf("an inline font sits under no name".to_string()));
    };
    let id = editor.alloc_id();
    editor.insert_modified(id, font);
    let patch = Patch {
        at: Loc { root: at.root, path: path.to_vec() },
        edits: vec![Edit::Put(name.clone(), Object::Reference(ObjectRef::new(id, 0)))],
    };
    if !apply(editor, &patch) {
        return Err(crate::error::Error::InvalidPdf(format!("the resources naming the font {name} cannot be changed")));
    }
    Ok(())
}

/// What a conversion reads off the document, once: the walk over everything
/// its pages draw, and the font objects by name. A fix that replaces the
/// document drops both.
#[derive(Default)]
struct Read {
    walk: Option<crate::host::pdfa_graphics::Found>,
    #[cfg(feature = "rendering")]
    fonts: Option<FontObjects>,
}
// ── end pdf_manipulator patch ──

/// Configuration options for PDF/A conversion.
#[derive(Debug, Clone)]
pub struct ConversionConfig {
    /// Whether to embed fonts that are not embedded.
    pub embed_fonts: bool,
    /// Whether to remove JavaScript.
    pub remove_javascript: bool,
    /// Whether to remove encryption.
    pub remove_encryption: bool,
    /// Whether to flatten transparency (for PDF/A-1).
    pub flatten_transparency: bool,
    /// Whether to remove embedded files (for PDF/A-1/2).
    pub remove_embedded_files: bool,
    /// Whether to add structure tree (for level A).
    pub add_structure: bool,
    /// sRGB ICC profile data (optional, built-in default used if None).
    pub icc_profile: Option<Vec<u8>>,
}

impl Default for ConversionConfig {
    fn default() -> Self {
        Self {
            embed_fonts: true,
            remove_javascript: true,
            remove_encryption: true,
            flatten_transparency: true,
            remove_embedded_files: true,
            add_structure: false,
            icc_profile: None,
        }
    }
}

impl ConversionConfig {
    /// Create a new default configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set whether to embed fonts.
    pub fn embed_fonts(mut self, embed: bool) -> Self {
        self.embed_fonts = embed;
        self
    }

    /// Set whether to remove JavaScript.
    pub fn remove_javascript(mut self, remove: bool) -> Self {
        self.remove_javascript = remove;
        self
    }

    /// Set whether to flatten transparency.
    pub fn flatten_transparency(mut self, flatten: bool) -> Self {
        self.flatten_transparency = flatten;
        self
    }

    /// Set whether to add structure tree.
    pub fn add_structure(mut self, add: bool) -> Self {
        self.add_structure = add;
        self
    }

    /// Set custom ICC profile data.
    pub fn with_icc_profile(mut self, profile: Vec<u8>) -> Self {
        self.icc_profile = Some(profile);
        self
    }
}

/// Result of PDF/A conversion.
#[derive(Debug, Clone)]
pub struct ConversionResult {
    /// Whether conversion was successful.
    pub success: bool,
    /// Target PDF/A level.
    pub level: PdfALevel,
    /// Validation result after conversion.
    pub validation: ValidationResult,
    /// Actions taken during conversion.
    pub actions: Vec<ConversionAction>,
    /// Errors that prevented conversion.
    pub errors: Vec<ConversionError>,
    // ── pdf_manipulator patch: the report names each scaled stand-in ──
    /// The fonts embedded with a substitute whose glyphs were scaled to the
    /// file's widths.
    pub stand_ins: Vec<StandIn>,
    // ── end pdf_manipulator patch ──
}

// ── pdf_manipulator patch: the report names each scaled stand-in ──
/// A font the file only named, embedded with a substitute face whose glyphs
/// were scaled sideways to the file's `/Widths`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandIn {
    /// The font's name, as the file has it.
    pub font: String,
    /// The PostScript name of the face that stands in.
    pub face: String,
}
// ── end pdf_manipulator patch ──

impl ConversionResult {
    /// Create a new conversion result.
    fn new(level: PdfALevel) -> Self {
        Self {
            success: false,
            level,
            validation: ValidationResult::new(level),
            actions: Vec::new(),
            errors: Vec::new(),
            stand_ins: Vec::new(),
        }
    }

    /// Add an action to the result.
    fn add_action(&mut self, action: ConversionAction) {
        self.actions.push(action);
    }

    /// Add an error to the result.
    fn add_error(&mut self, error: ConversionError) {
        self.errors.push(error);
    }
}

/// Action taken during conversion.
#[derive(Debug, Clone)]
pub struct ConversionAction {
    /// Type of action.
    pub action_type: ActionType,
    /// Description of what was done.
    pub description: String,
    /// Related error code that was fixed (if any).
    pub fixed_error: Option<ErrorCode>,
}

impl ConversionAction {
    /// Create a new conversion action.
    fn new(action_type: ActionType, description: impl Into<String>) -> Self {
        Self {
            action_type,
            description: description.into(),
            fixed_error: None,
        }
    }

    /// Set the fixed error code.
    fn with_fixed_error(mut self, code: ErrorCode) -> Self {
        self.fixed_error = Some(code);
        self
    }
}

/// Types of conversion actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionType {
    /// Added XMP metadata.
    AddedXmpMetadata,
    /// Added PDF/A identification to XMP.
    AddedPdfaIdentification,
    // ── pdf_manipulator patch: a PDF/UA identification in the packet is described by its extension schema ──
    /// Described the PDF/UA identification schema in XMP.
    AddedXmpExtensionSchema,
    // ── end pdf_manipulator patch ──
    /// Embedded a font.
    EmbeddedFont,
    /// Added output intent.
    AddedOutputIntent,
    /// Removed JavaScript.
    RemovedJavaScript,
    /// Removed encryption.
    RemovedEncryption,
    /// Flattened transparency.
    FlattenedTransparency,
    /// Removed embedded files.
    RemovedEmbeddedFiles,
    /// Added structure tree.
    AddedStructure,
    /// Fixed annotation appearance.
    FixedAnnotation,
    // ── pdf_manipulator patch: actions PDF/A forbids are removed ──
    /// Removed actions PDF/A forbids.
    RemovedActions,
    /// Rewrote the PDF/A identification to the level converted to.
    RewrotePdfaIdentification,
    /// Removed or reset what a graphics rule of PDF/A forbids in a dictionary.
    FixedGraphics,
    /// Completed the file specification or the association of an embedded file.
    FixedEmbeddedFile,
    /// Left the bytes of the file to a full rewrite, which writes them clean.
    RewroteFile,
    // ── end pdf_manipulator patch ──
    /// Added document language.
    AddedLanguage,
}

// ── pdf_manipulator patch: the name an action goes by on the wire and in the Dart report ──
impl ActionType {
    /// The name the host reports this action by.
    pub fn wire_name(&self) -> &'static str {
        match self {
            Self::AddedXmpMetadata => "xmpMetadata",
            Self::AddedPdfaIdentification => "identification",
            Self::AddedXmpExtensionSchema => "extensionSchema",
            Self::EmbeddedFont => "font",
            Self::AddedOutputIntent => "outputIntent",
            Self::RemovedJavaScript => "javaScript",
            Self::RemovedEncryption => "encryption",
            Self::FlattenedTransparency => "transparency",
            Self::RemovedEmbeddedFiles => "embeddedFiles",
            Self::AddedStructure => "structure",
            Self::FixedAnnotation => "annotation",
            Self::RemovedActions => "actions",
            Self::RewrotePdfaIdentification => "identificationRewrite",
            Self::FixedGraphics => "graphics",
            Self::FixedEmbeddedFile => "fileSpecification",
            Self::RewroteFile => "fileRewrite",
            Self::AddedLanguage => "language",
        }
    }
}
// ── end pdf_manipulator patch ──

/// Error during conversion.
#[derive(Debug, Clone)]
pub struct ConversionError {
    /// The error that could not be fixed.
    pub error_code: ErrorCode,
    /// Description of why it couldn't be fixed.
    pub reason: String,
    // ── pdf_manipulator patch: the font a refusal names, so the host can say what is wrong with it ──
    /// The font the refusal is about, with what is wrong with it, when it is
    /// about a font.
    pub font: Option<(String, FontFault)>,
    // ── end pdf_manipulator patch ──
}

// ── pdf_manipulator patch: a font fault the host reports as its own error ──
/// What is wrong with the font a conversion could not embed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontFault {
    /// No face of the instance's fonts stands for it.
    Missing,
    /// The face the instance supplied may not be embedded; the licence flag
    /// that says so.
    NotEmbeddable(&'static str),
}
// ── end pdf_manipulator patch ──

impl ConversionError {
    /// Create a new conversion error.
    fn new(error_code: ErrorCode, reason: impl Into<String>) -> Self {
        Self {
            error_code,
            reason: reason.into(),
            font: None,
        }
    }

    /// Names the font the refusal is about, and what is wrong with it.
    fn with_font(mut self, name: &str, fault: FontFault) -> Self {
        self.font = Some((name.to_string(), fault));
        self
    }
}

/// PDF/A converter for transforming documents to PDF/A compliance.
#[derive(Debug, Clone)]
pub struct PdfAConverter {
    /// Target PDF/A level.
    level: PdfALevel,
    /// Conversion configuration.
    config: ConversionConfig,
    /// Validator for checking compliance.
    validator: PdfAValidator,
    // ── pdf_manipulator patch: cancel polled once per page / error / rule batch ──
    cancel: crate::cancel::CancelCheck,
    // ── end pdf_manipulator patch ──
}

impl PdfAConverter {
    /// Create a new PDF/A converter for the specified level.
    pub fn new(level: PdfALevel) -> Self {
        Self {
            level,
            config: ConversionConfig::default(),
            validator: PdfAValidator::new(),
            // ── pdf_manipulator patch ──
            cancel: crate::cancel::CancelCheck::none(),
            // ── end pdf_manipulator patch ──
        }
    }

    // ── pdf_manipulator patch: cancellable conversion ──
    /// Stop the conversion with the cancelled error at the next page,
    /// error or rule batch once `cancel` reports cancelled.
    pub fn with_cancel(mut self, cancel: crate::cancel::CancelCheck) -> Self {
        self.cancel = cancel;
        self
    }
    // ── end pdf_manipulator patch ──

    /// Set the conversion configuration.
    pub fn with_config(mut self, config: ConversionConfig) -> Self {
        self.config = config;
        self
    }

    /// Get the target PDF/A level.
    pub fn level(&self) -> PdfALevel {
        self.level
    }

    /// Convert a PDF document to PDF/A compliance.
    ///
    /// Internally builds a [`DocumentEditor`] from the document bytes, stages
    /// all mutations, commits them in a single save+reparse, then replaces the
    /// caller's document with the updated version.
    pub fn convert(&self, document: &mut PdfDocument) -> Result<ConversionResult> {
        // ── pdf_manipulator patch: the editor reads the source in windows ──
        let mut editor = DocumentEditor::from_document(document.reopen()?)?;
        // ── end pdf_manipulator patch ──
        // ── pdf_manipulator patch: staging and validating are separate steps ──
        let mut result = self.convert_with_editor(&mut editor)?;
        if !result.success {
            // Commit staged mutations so the validator reads the updated document.
            editor.commit_in_place()?;
            self.validate_converted(&mut editor, &mut result)?;
        }
        // ── end pdf_manipulator patch ──
        // Propagate the updated document to the caller.
        *document = editor.into_source();
        Ok(result)
    }

    /// Stages every fix on a [`DocumentEditor`] and nothing else: the editor
    /// is neither saved nor reopened, and the result carries the validation
    /// from before the fixes (`success` only when it was already compliant).
    /// [`Self::convert`] validates the committed document; the host path
    /// leaves the check to whoever opens the saved file.
    // ── pdf_manipulator patch: expose for PDF/A conversion via dispatch ──
    // (visibility change only — pub(crate) instead of private)
    // ── end pdf_manipulator patch ──
    pub(crate) fn convert_with_editor(&self, editor: &mut DocumentEditor) -> Result<ConversionResult> {
        use std::collections::HashSet;

        let mut result = ConversionResult::new(self.level);
        // ── pdf_manipulator patch: cancellable validation ──
        let (initial_validation, walk) =
            self.validator.validate_keeping_walk(editor.source_mut(), self.level, &self.cancel)?;
        let mut read = Read { walk, ..Read::default() };
        // ── end pdf_manipulator patch ──

        if initial_validation.is_compliant {
            result.success = true;
            result.validation = initial_validation;
            return Ok(result);
        }

        // Apply each fix once even if the same ErrorCode appears multiple times.
        let mut applied: HashSet<ErrorCode> = HashSet::new();
        // ── pdf_manipulator patch: the file is marked as PDF/A only when every fix worked ──
        // The metadata, the identification and the output intent are what make
        // a reader take the file for PDF/A, so they are staged after the other
        // fixes, and only when none of those failed.
        let claims = |code: ErrorCode| {
            matches!(
                code,
                ErrorCode::MissingXmpMetadata
                    | ErrorCode::MissingPdfaIdentification
                    | ErrorCode::XmpExtensionSchemaMissing
                    | ErrorCode::MissingOutputIntent
            )
        };
        // The codes the contents draw with each font object, read when the
        // first font that gets a substitute asks for them.
        let mut drawn: DrawnCodes = None;
        // A font fix gives every font object of a name its program, so the
        // errors the objects of one name raise are fixed once.
        let mut fonts_fixed: HashSet<Option<String>> = HashSet::new();
        // The fonts are embedded after the other fixes: one of them gives a page
        // that inherits its resources its own, which an inline font is then in.
        let fixes = || initial_validation.errors.iter().filter(|error| !claims(error.code));
        let fixes = fixes()
            .filter(|error| error.code != ErrorCode::FontNotEmbedded)
            .chain(fixes().filter(|error| error.code == ErrorCode::FontNotEmbedded));
        // cancel between fixes
        self.cancel.each(
            fixes,
            |error| {
                if error.code == ErrorCode::FontNotEmbedded && self.config.embed_fonts {
                    if !fonts_fixed.insert(error.location.clone()) {
                        return Ok(());
                    }
                    self.embed_missing_font(editor, error, &mut result, &mut drawn, &mut read)
                } else {
                    self.try_fix_error(editor, error, &mut result, &mut applied, &mut read)
                }
            },
        )?;
        if result.errors.is_empty() {
            self.cancel.each(
                initial_validation.errors.iter().filter(|error| claims(error.code)),
                |error| {
                    if error.code == ErrorCode::FontNotEmbedded && self.config.embed_fonts {
                        self.embed_missing_font(editor, error, &mut result, &mut drawn, &mut read)
                    } else {
                        self.try_fix_error(editor, error, &mut result, &mut applied, &mut read)
                    }
                },
            )?;

            // OutputIntents are required unconditionally for PDF/A-2/3.
            // The validator only reports DeviceColorWithoutIntent when it recognises
            // explicit RGB/CMYK operators, but many PDFs embed colour via images or
            // external graphics states that our content parser doesn't inspect.
            // Call add_output_intent always; it no-ops if OutputIntents already exists.
            if !applied.contains(&ErrorCode::MissingOutputIntent) {
                self.add_output_intent(editor, &mut result)?;
            }
        }
        // ── end pdf_manipulator patch ──

        // ── pdf_manipulator patch: the staged edits are not validated here ──
        result.validation = initial_validation;
        Ok(result)
    }

    /// Validates the committed document and records the outcome in `result`.
    fn validate_converted(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mut final_validation =
            self.validator.validate_cancellable(editor.source_mut(), self.level, &self.cancel)?;

        // Issue #451: certain standard-14 PostScript fonts have no open-source
        // equivalent in URW Base35 / SYSTEM_FONTDB and therefore can't be
        // embedded by `embed_font`. Treat them as known limitations rather
        // than hard errors — move the matching `FontNotEmbedded` entries
        // from `errors` to `warnings` so a converted PDF that's otherwise
        // compliant doesn't get marked as failed solely because of `Symbol`.
        downgrade_known_unembeddable_fonts(&mut final_validation);

        result.validation = final_validation.clone();
        result.success = final_validation.is_compliant;
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    // ── pdf_manipulator patch: one walk over the document serves the conversion ──
    /// The walk over everything the source document draws: the validator's,
    /// or one made now.
    fn walked<'r>(
        &self,
        editor: &mut DocumentEditor,
        read: &'r mut Read,
    ) -> Result<&'r crate::host::pdfa_graphics::Found> {
        let walk = match read.walk.take() {
            Some(walk) => walk,
            None => crate::host::pdfa_graphics::check(editor.source_mut(), &self.cancel, self.level.xmp_part() == "1")?,
        };
        Ok(read.walk.insert(walk))
    }

    /// The font objects whose `/BaseFont` is `name`: every name's are read
    /// together, the first time one is asked for.
    #[cfg(feature = "rendering")]
    fn font_objects(
        &self,
        editor: &mut DocumentEditor,
        read: &mut Read,
        name: &str,
    ) -> Result<Vec<(FontAt, std::collections::HashMap<String, Object>)>> {
        if read.fonts.is_none() {
            self.walked(editor, read)?;
            let shown = read.walk.as_ref().map_or(&[][..], |walk| walk.shown.as_slice());
            read.fonts = Some(collect_font_objects(editor.source_mut(), shown, &self.cancel)?);
        }
        Ok(read.fonts.as_ref().and_then(|fonts| fonts.get(name)).cloned().unwrap_or_default())
    }
    // ── end pdf_manipulator patch ──

    /// Try to fix a compliance error.
    fn try_fix_error(
        &self,
        editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
        applied: &mut std::collections::HashSet<ErrorCode>,
        read: &mut Read,
    ) -> Result<()> {
        // FontNotEmbedded is location-specific (each font is a separate error);
        // all other codes are document-level and only need to be applied once.
        // ── pdf_manipulator patch: an extension schema is fixed per prefix ──
        let per_location = matches!(
            error.code,
            ErrorCode::FontNotEmbedded | ErrorCode::XmpExtensionSchemaMissing | ErrorCode::InvalidFileStructure
        );
        if !per_location && !applied.insert(error.code) {
            return Ok(());
        }
        // ── end pdf_manipulator patch ──
        match error.code {
            // ── pdf_manipulator patch: an extension schema is fixed per prefix ──
            ErrorCode::XmpExtensionSchemaMissing => {
                self.describe_xmp_schema(editor, error, result)?;
            },
            // ── end pdf_manipulator patch ──
            ErrorCode::MissingXmpMetadata => {
                self.add_xmp_metadata(editor, result)?;
            },
            ErrorCode::MissingPdfaIdentification => {
                self.add_pdfa_identification(editor, result)?;
            },
            ErrorCode::FontNotEmbedded => {
                if self.config.embed_fonts {
                    self.embed_font(editor, error, result, read)?;
                } else {
                    result.add_error(ConversionError::new(
                        error.code,
                        "Font embedding disabled in configuration",
                    ));
                }
            },
            ErrorCode::MissingOutputIntent => {
                self.add_output_intent(editor, result)?;
            },
            // ── pdf_manipulator patch: the output intent added covers only the device colour spaces of its own profile ──
            ErrorCode::DeviceColorWithoutIntent => {
                self.check_device_colours_covered(editor, result, read)?;
            },
            // ── end pdf_manipulator patch ──
            ErrorCode::JavaScriptNotAllowed => {
                if self.config.remove_javascript {
                    self.remove_javascript(editor, result)?;
                } else {
                    result.add_error(ConversionError::new(
                        error.code,
                        "JavaScript removal disabled in configuration",
                    ));
                }
            },
            ErrorCode::EncryptionNotAllowed => {
                if self.config.remove_encryption {
                    self.remove_encryption(editor, result)?;
                } else {
                    result.add_error(ConversionError::new(
                        error.code,
                        "Document is encrypted and encryption removal is disabled",
                    ));
                }
            },
            ErrorCode::TransparencyNotAllowed => {
                if self.config.flatten_transparency && !self.level.allows_transparency() {
                    self.flatten_transparency(editor, result, read)?;
                } else if !self.level.allows_transparency() {
                    result.add_error(ConversionError::new(
                        error.code,
                        "Transparency flattening disabled for PDF/A-1",
                    ));
                }
            },
            ErrorCode::EmbeddedFileNotAllowed => {
                if self.config.remove_embedded_files && !self.level.allows_embedded_files() {
                    self.remove_embedded_files(editor, result)?;
                } else if !self.level.allows_embedded_files() {
                    result.add_error(ConversionError::new(
                        error.code,
                        "Embedded file removal disabled",
                    ));
                // ── pdf_manipulator patch: an embedded file with no relationship cannot be fixed ──
                // A level that allows embedded files reports this error for a
                // file spec with no /AFRelationship, which nothing here adds.
                } else {
                    result.add_error(ConversionError::new(
                        ErrorCode::EmbeddedFileNotAllowed,
                        "An embedded file has no /AFRelationship".to_string(),
                    ));
                // ── end pdf_manipulator patch ──
                }
            },
            ErrorCode::MissingDocumentStructure => {
                if self.config.add_structure && self.level.requires_structure() {
                    self.add_structure(editor, result)?;
                } else if self.level.requires_structure() {
                    result.add_error(ConversionError::new(
                        error.code,
                        "Structure tree generation not available; consider using PDF/A-*b level",
                    ));
                }
            },
            ErrorCode::MissingLanguage => {
                self.add_language(editor, result)?;
            },
            // ── pdf_manipulator patch: the file identifier is a rule of the validator ──
            // the full save writes the identifier
            ErrorCode::MissingFileId => {},
            // the level is refused whole: nothing is staged for it
            ErrorCode::LevelNotChecked => {
                result.add_error(ConversionError::new(error.code, error.message.clone()));
            },
            // ── end pdf_manipulator patch ──
            ErrorCode::MissingAppearanceStream => {
                self.fix_annotation_appearance(editor, error, result)?;
            },
            // ── pdf_manipulator patch: an annotation with no appearance is given one ──
            ErrorCode::InvalidAnnotation => {
                self.fill_annotation_appearances(editor, error, result)?;
                self.fix_annotations(editor, result)?;
            },
            ErrorCode::InvalidPdfaIdentification => {
                self.rewrite_pdfa_identification(editor, result)?;
            },
            // the metadata stream is stored plain
            ErrorCode::InvalidXmpPacket if error.clause.as_deref() == Some("6.7.2") => {
                self.unfilter_metadata(editor, result)?;
            },
            // the entries of the information dictionary the packet does not repeat
            ErrorCode::InfoNotInXmp => {
                self.mirror_info(editor, result)?;
            },
            ErrorCode::InvalidAction => {
                let outcome = crate::host::pdfa_fixes::remove_forbidden_actions(editor, &self.cancel)?;
                Self::record(outcome, ErrorCode::InvalidAction, result);
            },
            ErrorCode::InvalidForm => {
                let outcome = crate::host::pdfa_fixes::fix_form(editor);
                Self::record(outcome, ErrorCode::InvalidForm, result);
            },
            ErrorCode::InvalidGraphics => {
                self.fix_graphics(editor, result, read, crate::host::pdfa_graphics::IssueKind::Graphics, ErrorCode::InvalidGraphics)?;
            },
            ErrorCode::InvalidFileStructure => {
                let clause = error.clause.as_deref().unwrap_or("");
                if clause == "6.1.12" && error.message.contains("other than") {
                    let outcome = crate::host::pdfa_fixes::remove_extra_permissions(editor);
                    Self::record(outcome, ErrorCode::InvalidFileStructure, result);
                } else if clause == "6.1.10" && error.message.contains("LZWDecode") {
                    let outcome = crate::host::pdfa_fixes::recode_lzw(editor, &self.cancel)?;
                    Self::record(outcome, ErrorCode::InvalidFileStructure, result);
                } else if crate::host::pdfa_file::rewrite_clears(clause, &error.message) {
                    editor.require_rewrite("the source's own bytes break a rule of PDF/A that only a full rewrite writes clean");
                    result.add_action(
                        ConversionAction::new(ActionType::RewroteFile, error.message.clone())
                            .with_fixed_error(ErrorCode::InvalidFileStructure),
                    );
                } else {
                    result.add_error(ConversionError::new(error.code, format!("Cannot automatically fix: {}", error.message)));
                }
            },
            ErrorCode::MissingAfRelationship => {
                let outcome = crate::host::pdfa_fixes::fix_embedded_files(editor, &self.cancel)?;
                Self::record(outcome, ErrorCode::MissingAfRelationship, result);
            },
            ErrorCode::InvalidFont => {
                self.fix_graphics(editor, result, read, crate::host::pdfa_graphics::IssueKind::Font, ErrorCode::InvalidFont)?;
            },
            // ── end pdf_manipulator patch ──
            // Errors that cannot be automatically fixed
            ErrorCode::FontMissingTables
            | ErrorCode::FontInvalidEncoding
            | ErrorCode::FontMissingToUnicode
            | ErrorCode::InvalidIccProfile
            | ErrorCode::IccProfileVersionMismatch
            | ErrorCode::InvalidImageColorSpace
            | ErrorCode::UnsupportedImageCompression
            | ErrorCode::LzwCompressionNotAllowed
            | ErrorCode::InvalidStructureTree
            | ErrorCode::MultimediaNotAllowed
            | ErrorCode::ExternalContentNotAllowed
            | ErrorCode::LaunchActionNotAllowed
            // ── pdf_manipulator patch: MissingAfRelationship has a fix of its own, above ──
            // ── end pdf_manipulator patch ──
            | ErrorCode::PostScriptNotAllowed
            | ErrorCode::ReferenceXObjectNotAllowed
            | ErrorCode::OptionalContentIssue
            // ── pdf_manipulator patch: user metadata is never rewritten to pass a rule ──
            | ErrorCode::InvalidXmpPacket
            | ErrorCode::InvalidXmpProperty
            // ── end pdf_manipulator patch ──
            | ErrorCode::XmpMetadataMismatch => {
                result.add_error(ConversionError::new(
                    error.code,
                    format!("Cannot automatically fix: {}", error.message),
                ));
            },
        }

        Ok(())
    }

    /// Add an XMP metadata stream to the document catalog.
    ///
    /// Allocates a new stream object with `/Type /Metadata /Subtype /XML`
    /// and updates the catalog's `/Metadata` entry to reference it.
    /// Per ISO 19005-1 §6.7.11 the stream must not be compressed.
    fn add_xmp_metadata(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mirrored = if self.level.xmp_part() == "1" {
            let info = crate::host::pdfa_info::info_entries(editor.source_mut());
            let all: Vec<&str> = info.iter().map(|(key, _)| *key).collect();
            crate::host::pdfa_info::mirror_block(&info, &all)
        } else {
            String::new()
        };
        let xmp_bytes = self.generate_xmp_metadata_with(&mirrored).into_bytes();

        // Build the XMP stream — no /Filter, XMP must be plaintext per PDF/A spec.
        let mut stream_dict = std::collections::HashMap::new();
        stream_dict.insert("Type".to_string(), Object::Name("Metadata".to_string()));
        stream_dict.insert("Subtype".to_string(), Object::Name("XML".to_string()));
        stream_dict.insert("Length".to_string(), Object::Integer(xmp_bytes.len() as i64));
        // ── pdf_manipulator patch: stream bodies are StreamBody ──
        let xmp_stream = Object::stream(stream_dict, bytes::Bytes::from(xmp_bytes));
        // ── end pdf_manipulator patch ──

        let xmp_id = editor.alloc_id();
        editor.insert_modified(xmp_id, xmp_stream);

        // Patch the catalog to reference the new XMP stream.
        let mut catalog = load_catalog_for_edit(editor)?;
        catalog.insert("Metadata".to_string(), Object::Reference(ObjectRef::new(xmp_id, 0)));
        let catalog_id = catalog_object_id(editor)?;
        editor.insert_modified(catalog_id, Object::Dictionary(catalog));

        result.add_action(
            ConversionAction::new(ActionType::AddedXmpMetadata, "Added XMP metadata stream")
                .with_fixed_error(ErrorCode::MissingXmpMetadata),
        );
        Ok(())
    }

    /// Inject PDF/A identification into an existing XMP metadata stream.
    ///
    /// If the catalog already has a `/Metadata` stream, the `pdfaid:part` and
    /// `pdfaid:conformance` nodes are spliced in before `</rdf:RDF>`.  If the
    /// stream is absent or unreadable, falls back to [`add_xmp_metadata`].
    // ── pdf_manipulator patch: the engine proof stages the identification on its own ──
    pub(crate) fn add_pdfa_identification(
    // ── end pdf_manipulator patch ──
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let catalog = load_catalog_for_edit(editor)?;

        let metadata_ref = match catalog.get("Metadata").and_then(|o| o.as_reference()) {
            Some(r) => r,
            None => return self.add_xmp_metadata(editor, result),
        };

        // Prefer a version already staged in this conversion run.
        let current = editor
            .get_modified(metadata_ref.id)
            .cloned()
            .or_else(|| editor.source().load_object(metadata_ref).ok());

        // ── pdf_manipulator patch: the packet is read as XML events and copied in pieces, never held as text ──
        let Some(Object::Stream { dict: mut stream_dict, body }) = current else {
            return self.add_xmp_metadata(editor, result);
        };
        let block = pdfaid_block(self.level.xmp_part(), self.level.xmp_conformance());
        let patched_bytes = match splice_before_rdf_close(&stream_dict, &body, Some(&block), true)? {
            Spliced::Patched(bytes) => bytes,
            // The packet identifies a part, in whole or in part: a second block would say it twice.
            Spliced::Identified => {
                result.add_error(ConversionError::new(
                    ErrorCode::MissingPdfaIdentification,
                    "The PDF/A identification of the XMP metadata is incomplete and cannot be completed",
                ));
                return Ok(());
            },
            // No RDF root to splice into: rebuild the packet from scratch.
            _ => return self.add_xmp_metadata(editor, result),
        };
        // ── end pdf_manipulator patch ──
        stream_dict.insert("Length".to_string(), Object::Integer(patched_bytes.len() as i64));
        // Remove any compression filter — PDF/A requires plaintext XMP.
        stream_dict.remove("Filter");
        stream_dict.remove("DecodeParms");

        editor.insert_modified(
            metadata_ref.id,
            // ── pdf_manipulator patch: stream bodies are StreamBody ──
            Object::stream(stream_dict, patched_bytes),
            // ── end pdf_manipulator patch ──
        );

        result.add_action(
            ConversionAction::new(
                ActionType::AddedPdfaIdentification,
                format!(
                    "Added PDF/A-{}{} identification",
                    self.level.xmp_part(),
                    self.level.xmp_conformance().to_lowercase()
                ),
            )
            .with_fixed_error(ErrorCode::MissingPdfaIdentification),
        );
        Ok(())
    }

    /// PDF/A-1 (6.7.2): stores the metadata stream decoded, with no Filter.
    fn unfilter_metadata(&self, editor: &mut DocumentEditor, result: &mut ConversionResult) -> Result<()> {
        use std::io::Read;
        let catalog = load_catalog_for_edit(editor)?;
        let Some(metadata_ref) = catalog.get("Metadata").and_then(|o| o.as_reference()) else {
            return Ok(());
        };
        let current = editor.get_modified(metadata_ref.id).cloned().or_else(|| editor.source().load_object(metadata_ref).ok());
        let Some(Object::Stream { dict, body }) = current else {
            return Ok(());
        };
        let mut plain = Vec::new();
        let read = crate::decoders::stream::reader_in(&dict, body.origin(), || body.raw_reader())
            .and_then(|reader| reader.take(64 * 1024 * 1024).read_to_end(&mut plain).map_err(crate::error::Error::from));
        if read.is_err() {
            result.add_error(ConversionError::new(ErrorCode::InvalidXmpPacket, "The XMP metadata stream does not decode".to_string()));
            return Ok(());
        }
        let mut dict = dict;
        dict.remove("Filter");
        dict.remove("DecodeParms");
        dict.insert("Length".to_string(), Object::Integer(plain.len() as i64));
        editor.insert_modified(metadata_ref.id, Object::stream(dict, bytes::Bytes::from(plain)));
        result.add_action(
            ConversionAction::new(ActionType::AddedXmpMetadata, "Stored the XMP metadata stream with no filter")
                .with_fixed_error(ErrorCode::InvalidXmpPacket),
        );
        Ok(())
    }

    /// PDF/A-1 (6.7.3): writes the entries of the information dictionary that
    /// the packet lacks into the packet. An entry that is no string, or that the
    /// packet holds with another value, is an error: no fix keeps both.
    fn mirror_info(&self, editor: &mut DocumentEditor, result: &mut ConversionResult) -> Result<()> {
        use crate::host::pdfa_info::{info_entries, mirror_block, read_side, Gap};
        let info = info_entries(editor.source_mut());
        let side = read_side(editor.source());
        let mut absent: Vec<&str> = Vec::new();
        for (key, value) in &info {
            match side.gap(key, value) {
                None => {},
                Some(Gap::Absent) => absent.push(key),
                Some(Gap::NotString) => result.add_error(ConversionError::new(
                    ErrorCode::InfoNotInXmp,
                    format!("The {key} entry of the document information dictionary is not a string, so no XMP property can repeat it"),
                )),
                Some(Gap::Differs) => result.add_error(ConversionError::new(
                    ErrorCode::InfoNotInXmp,
                    format!("The {key} entry of the document information dictionary and its XMP property differ, and no fix keeps both"),
                )),
            }
        }
        let block = mirror_block(&info, &absent);
        let catalog = load_catalog_for_edit(editor)?;
        // A document with no packet gets one that says every entry.
        let Some(metadata_ref) = catalog.get("Metadata").and_then(|o| o.as_reference()) else {
            return Ok(());
        };
        if block.is_empty() {
            return Ok(());
        }
        let current = editor.get_modified(metadata_ref.id).cloned().or_else(|| editor.source().load_object(metadata_ref).ok());
        let Some(Object::Stream { dict: mut stream_dict, body }) = current else {
            result.add_error(ConversionError::new(ErrorCode::InfoNotInXmp, "The XMP metadata is not a stream".to_string()));
            return Ok(());
        };
        match splice_before_rdf_close(&stream_dict, &body, Some(&block), false)? {
            Spliced::Patched(bytes) => {
                stream_dict.insert("Length".to_string(), Object::Integer(bytes.len() as i64));
                stream_dict.remove("Filter");
                stream_dict.remove("DecodeParms");
                editor.insert_modified(metadata_ref.id, Object::stream(stream_dict, bytes));
                result.add_action(
                    ConversionAction::new(ActionType::AddedXmpMetadata, "Wrote the entries of the information dictionary into the XMP metadata")
                        .with_fixed_error(ErrorCode::InfoNotInXmp),
                );
            },
            _ => result.add_error(ConversionError::new(
                ErrorCode::InfoNotInXmp,
                "The XMP packet cannot be patched to repeat the information dictionary".to_string(),
            )),
        }
        Ok(())
    }

    // ── pdf_manipulator patch: the PDF/UA identification in a packet is described by its extension schema ──
    /// Writes the extension schema of the XMP properties `error` names into the
    /// packet when it is the PDF/UA identification schema; the schema of any
    /// other prefix is not known here, so the error is left unfixed.
    fn describe_xmp_schema(
        &self,
        editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let unfixed = |result: &mut ConversionResult| {
            result.add_error(ConversionError::new(
                error.code,
                format!("Cannot automatically fix: {}", error.message),
            ));
        };
        if error.location.as_deref() != Some(crate::host::xmp_schemas::PDFUA_NAMESPACE) {
            unfixed(result);
            return Ok(());
        }
        let catalog = load_catalog_for_edit(editor)?;
        let Some(metadata_ref) = catalog.get("Metadata").and_then(|o| o.as_reference()) else {
            unfixed(result);
            return Ok(());
        };
        // Prefer a version already staged in this conversion run.
        let current = editor
            .get_modified(metadata_ref.id)
            .cloned()
            .or_else(|| editor.source().load_object(metadata_ref).ok());
        let Some(Object::Stream { dict: mut stream_dict, body }) = current else {
            unfixed(result);
            return Ok(());
        };
        let patched_bytes = match splice_before_rdf_close(&stream_dict, &body, None, false)? {
            Spliced::Patched(bytes) => bytes,
            Spliced::Unchanged | Spliced::Identified => return Ok(()),
            Spliced::Unreadable => {
                unfixed(result);
                return Ok(());
            },
        };
        stream_dict.insert("Length".to_string(), Object::Integer(patched_bytes.len() as i64));
        // Remove any compression filter — PDF/A requires plaintext XMP.
        stream_dict.remove("Filter");
        stream_dict.remove("DecodeParms");
        editor.insert_modified(metadata_ref.id, Object::stream(stream_dict, patched_bytes));
        result.add_action(
            ConversionAction::new(
                ActionType::AddedXmpExtensionSchema,
                "Described the PDF/UA identification schema in the XMP metadata",
            )
            .with_fixed_error(ErrorCode::XmpExtensionSchemaMissing),
        );
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    /// Embed a missing font from the executor's font env.
    ///
    /// Walks every page's /Resources/Font dict to find the font object whose /BaseFont
    /// matches `error.location`, then loads the matching face from fontdb and writes a
    /// FontFile2 stream + updated FontDescriptor back to the editor.
    #[cfg(feature = "rendering")]
    fn embed_font(
        &self,
        editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
        read: &mut Read,
    ) -> Result<()> {
        let font_name = error.location.as_deref().unwrap_or("Unknown").to_string();
        // ── pdf_manipulator patch: the walk polls the cancel check ──
        let font_objects = self.font_objects(editor, read, &font_name)?;
        // ── end pdf_manipulator patch ──
        if font_objects.is_empty() {
            result.add_error(ConversionError::new(
                ErrorCode::FontNotEmbedded,
                format!("Font '{}' not found in document resources", font_name),
            ));
            return Ok(());
        }

        // Load font bytes from the executor's font env.
        let font_bytes = match load_env_font_bytes(&font_name) {
            Some((b, _)) => b,
            None => {
                result.add_error(ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!(
                        "Font '{}' has no face in the instance's fonts; add its family to PdfConfig.fonts to embed it",
                        font_name
                    ),
                ).with_font(&font_name, FontFault::Missing));
                return Ok(());
            },
        };

        if let Some(reason) = crate::host::font_env::embedding_refusal(&font_bytes, false) {
            result.add_error(
                ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!("Font '{font_name}' cannot be embedded: {reason}"),
                )
                .with_font(&font_name, FontFault::NotEmbeddable(reason)),
            );
            return Ok(());
        }

        // Write the font file as a FontFile2 stream.
        let mut ff_dict = std::collections::HashMap::new();
        ff_dict.insert("Length".to_string(), Object::Integer(font_bytes.len() as i64));
        let ff_id = editor.alloc_id();
        editor.insert_modified(
            ff_id,
            // ── pdf_manipulator patch: stream bodies are StreamBody ──
            Object::stream(ff_dict, bytes::Bytes::from(font_bytes)),
            // ── end pdf_manipulator patch ──
        );

        // Update every matching font object to reference a FontDescriptor with FontFile2.
        for (at, mut font_dict) in font_objects {
            // ── pdf_manipulator patch: a cancel stops the rewrite before the next font ──
            self.cancel.check()?;
            // ── end pdf_manipulator patch ──
            // Build or update the FontDescriptor.
            let desc_id = match font_dict
                .get("FontDescriptor")
                .and_then(|o| o.as_reference())
            {
                Some(r) => {
                    // Load existing descriptor and add FontFile2 to it.
                    if let Ok(existing) = editor.source().load_object(r) {
                        if let Some(mut d) = existing.as_dict().cloned() {
                            d.insert(
                                "FontFile2".to_string(),
                                Object::Reference(ObjectRef::new(ff_id, 0)),
                            );
                            editor.insert_modified(r.id, Object::Dictionary(d));
                            r.id
                        } else {
                            build_font_descriptor(editor, &font_dict, ff_id)
                        }
                    } else {
                        build_font_descriptor(editor, &font_dict, ff_id)
                    }
                },
                None => build_font_descriptor(editor, &font_dict, ff_id),
            };
            font_dict.insert(
                "FontDescriptor".to_string(),
                Object::Reference(ObjectRef::new(desc_id, 0)),
            );
            place_font(editor, &at, Object::Dictionary(font_dict))?;
        }

        result.add_action(
            ConversionAction::new(
                ActionType::EmbeddedFont,
                format!("Embedded font '{}' from the instance's fonts as FontFile2 stream", font_name),
            )
            .with_fixed_error(ErrorCode::FontNotEmbedded),
        );
        Ok(())
    }

    /// Font embedding requires the `rendering` feature (provides fontdb).
    #[cfg(not(feature = "rendering"))]
    fn embed_font(
        &self,
        _editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
        _read: &mut Read,
    ) -> Result<()> {
        let font_name = error.location.as_deref().unwrap_or("Unknown");
        result.add_error(ConversionError::new(
            ErrorCode::FontNotEmbedded,
            format!(
                "Font '{}' cannot be embedded without the `rendering` feature \
                 (rebuild with --features rendering)",
                font_name
            ),
        ));
        Ok(())
    }

    // ── pdf_manipulator patch: the standard text fonts get a program of their own ──
    /// Embed a font the document names without a program. Helvetica, Times and
    /// Courier get a subset of a Liberation face with the widths and codes of
    /// the font they replace (`host::font_embed`); any other name is looked up
    /// in the system fonts. A font that cannot be embedded is recorded as an
    /// error and nothing of it is staged.
    #[cfg(feature = "rendering")]
    fn embed_missing_font(
        &self,
        editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
        drawn: &mut DrawnCodes,
        read: &mut Read,
    ) -> Result<()> {
        use crate::fonts::FontInfo;
        use crate::host::font_embed::{
            codes_from, drawn_codes, retrofit, Codes, Retrofit,
        };
        use std::collections::HashMap;

        let name = error.location.as_deref().unwrap_or("Unknown").to_string();
        if is_known_unembeddable_font(&name) {
            result.add_error(ConversionError::new(
                ErrorCode::FontNotEmbedded,
                format!("Font '{name}' has no embeddable substitute"),
            ));
            return Ok(());
        }
        let objects = self.font_objects(editor, read, &name)?;
        if objects.is_empty() {
            // The validator calls a font with no `/BaseFont` "Unknown".
            let reason = if name == "Unknown" {
                "A font with no /BaseFont cannot be embedded: nothing says which face it stands for".to_string()
            } else {
                format!("Font '{name}' not found in document resources")
            };
            result.add_error(ConversionError::new(ErrorCode::FontNotEmbedded, reason));
            return Ok(());
        }
        let subtype_of = |dict: &HashMap<String, Object>| -> String {
            dict.get("Subtype").and_then(|o| o.as_name()).unwrap_or("").to_string()
        };
        if objects.iter().any(|(_, dict)| subtype_of(dict) == "Type0") {
            result.add_error(ConversionError::new(
                ErrorCode::FontNotEmbedded,
                format!("Font '{name}' cannot be embedded: it is a CID-keyed font, the file holds no font program a reader can use for it, and there is no stand-in for a CID-keyed font"),
            ));
            return Ok(());
        }
        // The face is the instance's: a family of its own, or a standard face
        // of its `PdfConfig.fonts`. An instance with none for the name
        // refuses, and the host names the font.
        // The face of the name, else, for a bundled family's style it lacks
        // and widths the file states, the face of the nearest style, scaled to
        // them.
        let exact = load_env_font_bytes(&name);
        let has_twin = exact.is_some();
        let Some((face, face_name)) = exact.or_else(|| load_nearest_font_bytes(&name, &objects, editor.source()))
        else {
            if objects.iter().all(|(_, dict)| subtype_of(dict) == "TrueType") {
                return self.embed_font(editor, error, result, read);
            }
            result.add_error(
                ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!("Font '{name}' has no face in the instance's fonts; add its family to PdfConfig.fonts to embed it"),
                )
                .with_font(&name, FontFault::Missing),
            );
            return Ok(());
        };
        if let Some(reason) = crate::host::font_env::embedding_refusal(&face, true) {
            result.add_error(
                ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!("Font '{name}' cannot be embedded: {reason}"),
                )
                .with_font(&name, FontFault::NotEmbeddable(reason)),
            );
            return Ok(());
        }
        if drawn.is_none() {
            let pages = editor
                .source_mut()
                .all_page_refs()
                .unwrap_or_default()
                .into_iter()
                .map(|page| page.id)
                .collect();
            *drawn = Some(drawn_codes(editor.source(), editor.staged_objects(), pages, &self.cancel)?);
        }

        let mut made: Vec<(Codes, Option<[f32; 256]>, Retrofit)> = Vec::new();
        let mut fonts: Vec<(FontAt, HashMap<String, Object>)> = Vec::new();
        let mut scaled_to_the_file = false;
        for (at, dict) in &objects {
            self.cancel.check()?;
            let subtype = subtype_of(dict);
            if !matches!(subtype.as_str(), "Type1" | "MMType1" | "TrueType") {
                result.add_error(ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!("Font '{name}' ({subtype}) is not a simple font"),
                ));
                return Ok(());
            }
            let info = FontInfo::from_dict(&Object::Dictionary(dict.clone()), editor.source())?;
            // ZapfDingbats has its own built-in encoding and glyph names.
            let read = if crate::fonts::font_dict::is_zapf_dingbats(&info.base_font) {
                Ok(crate::fonts::font_dict::zapf_dingbats_codes(&info.diff_glyph_names))
            } else {
                codes_from(&info.encoding, &info.multi_char_map, &info.diff_glyph_names)
            };
            let codes =
                match read {
                    Ok(codes) => codes,
                    Err(reason) => {
                        result.add_error(ConversionError::new(
                            ErrorCode::FontNotEmbedded,
                            format!("Font '{name}' cannot be embedded: {reason}"),
                        ));
                        return Ok(());
                    },
                };
            let Some(Some(shown)) = drawn.as_ref() else {
                result.add_error(ConversionError::new(
                    ErrorCode::FontNotEmbedded,
                    format!(
                        "Font '{name}' cannot be embedded: the content that draws it could not be read"
                    ),
                ));
                return Ok(());
            };
            let used = match at {
                FontAt::Object(id) => shown.get(id),
                FontAt::Inline { codes, .. } => Some(codes),
            };
            if let Some(set) = used {
                let unnamed = (0..=255u8).find(|&code| {
                    set[usize::from(code >> 6)] >> (code & 63) & 1 == 1 && codes[usize::from(code)].is_none()
                });
                if let Some(code) = unnamed {
                    result.add_error(ConversionError::new(
                        ErrorCode::FontNotEmbedded,
                        format!(
                            "Font '{name}' cannot be embedded: the content draws code {code}, which its encoding gives no character"
                        ),
                    ));
                    return Ok(());
                }
            }
            // Where the face's advances are the file's, it stands in as it is:
            // else its glyphs are scaled to the file's widths, or every line
            // would move.
            let set = used;
            let differs = set.is_some_and(|set| {
                advance_difference(&face, &codes, set, info.widths.as_deref(), info.first_char)
            });
            let widths = (!has_twin || differs)
                .then(|| file_widths(editor.source(), dict, &info, set, &codes, &face));
            scaled_to_the_file |= widths.is_some();
            let index = match made.iter().position(|(known, scaled, _)| *known == codes && *scaled == widths) {
                Some(index) => index,
                None => match retrofit(&face, &name, &codes, widths.as_ref(), &mut || editor.alloc_id()) {
                    Ok(built) => {
                        made.push((codes, widths, built));
                        made.len() - 1
                    },
                    Err(reason) => {
                        result.add_error(ConversionError::new(
                            ErrorCode::FontNotEmbedded,
                            format!("Font '{name}' cannot be embedded: {reason}"),
                        ));
                        return Ok(());
                    },
                },
            };
            let mut font = made[index].2.font.clone();
            if let Some(own) = dict.get("ToUnicode") {
                font.insert("ToUnicode".to_string(), own.clone());
            }
            fonts.push((at.clone(), font));
        }

        for (_, _, built) in made {
            for (object_id, object) in built.objects {
                editor.insert_modified(object_id, object);
            }
        }
        self.cancel.each(fonts, |(at, font)| place_font(editor, &at, Object::Dictionary(font)))?;
        result.add_action(
            ConversionAction::new(
                ActionType::EmbeddedFont,
                format!("Embedded a substitute for '{name}' as a TrueType subset"),
            )
            .with_fixed_error(ErrorCode::FontNotEmbedded),
        );
        if scaled_to_the_file {
            result.stand_ins.push(StandIn { font: name, face: face_name });
        }
        Ok(())
    }

    /// Without the `rendering` feature there is no substitute face to embed.
    #[cfg(not(feature = "rendering"))]
    fn embed_missing_font(
        &self,
        editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
        _drawn: &mut DrawnCodes,
        read: &mut Read,
    ) -> Result<()> {
        self.embed_font(editor, error, result, read)
    }
    // ── end pdf_manipulator patch ──

    /// Write a real /OutputIntents array with an embedded sRGB ICC profile stream.
    fn add_output_intent(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mut catalog = load_catalog_for_edit(editor)?;
        if catalog.contains_key("OutputIntents") {
            return Ok(());
        }

        let icc_bytes: Vec<u8> = self
            .config
            .icc_profile
            .clone()
            .unwrap_or_else(|| Self::get_srgb_icc_profile().to_vec());

        // Build the ICC profile stream — uncompressed; PDF/A allows but does not
        // require compression here and plaintext is simplest for validation.
        let mut icc_dict = std::collections::HashMap::new();
        icc_dict.insert("N".to_string(), Object::Integer(icc_channel_count(&icc_bytes) as i64));
        icc_dict.insert("Length".to_string(), Object::Integer(icc_bytes.len() as i64));
        // ── pdf_manipulator patch: stream bodies are StreamBody ──
        let icc_stream = Object::stream(icc_dict, bytes::Bytes::from(icc_bytes));
        // ── end pdf_manipulator patch ──
        let icc_id = editor.alloc_id();
        editor.insert_modified(icc_id, icc_stream);

        // Build the OutputIntent dictionary.
        let mut oi = std::collections::HashMap::new();
        oi.insert("Type".to_string(), Object::Name("OutputIntent".to_string()));
        oi.insert("S".to_string(), Object::Name("GTS_PDFA1".to_string()));
        oi.insert(
            "OutputConditionIdentifier".to_string(),
            Object::text_string("sRGB IEC61966-2.1"),
        );
        oi.insert("RegistryName".to_string(), Object::text_string("http://www.color.org"));
        oi.insert("Info".to_string(), Object::text_string("sRGB IEC61966-2.1"));
        oi.insert("DestOutputProfile".to_string(), Object::Reference(ObjectRef::new(icc_id, 0)));

        catalog.insert("OutputIntents".to_string(), Object::Array(vec![Object::Dictionary(oi)]));
        let cat_id = catalog_object_id(editor)?;
        editor.insert_modified(cat_id, Object::Dictionary(catalog));

        result.add_action(
            ConversionAction::new(
                ActionType::AddedOutputIntent,
                "Added sRGB OutputIntent (GTS_PDFA1) with embedded ICC profile",
            )
            .with_fixed_error(ErrorCode::MissingOutputIntent),
        );
        Ok(())
    }

    /// Remove JavaScript from /Names/JavaScript, /OpenAction (if JS), and /AA entries.
    fn remove_javascript(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mut touched = false;

        // 1. /Names /JavaScript tree
        if let Some((mut names, names_id)) = load_names_for_edit(editor)? {
            if names.remove("JavaScript").is_some() {
                store_names(editor, names, names_id)?;
                touched = true;
            }
        }

        // 2. Catalog /OpenAction if it is a JavaScript action.
        let mut catalog = load_catalog_for_edit(editor)?;
        let mut catalog_changed = false;
        if action_is_javascript(catalog.get("OpenAction"), editor) {
            catalog.remove("OpenAction");
            catalog_changed = true;
        }
        if let Some(aa_obj) = catalog.get("AA").cloned() {
            if let Some(cleaned) = strip_js_from_aa(&aa_obj, editor) {
                if cleaned.is_empty() {
                    catalog.remove("AA");
                } else {
                    catalog.insert("AA".to_string(), Object::Dictionary(cleaned));
                }
                catalog_changed = true;
            }
        }
        if catalog_changed {
            let cat_id = catalog_object_id(editor)?;
            editor.insert_modified(cat_id, Object::Dictionary(catalog));
            touched = true;
        }

        // 3. Per-page /AA entries.
        // Single tree walk; per-index get_page_ref in a loop is O(n²).
        let page_refs = editor.source().all_page_refs().unwrap_or_default();
        for page_ref in page_refs {
            // ── pdf_manipulator patch ──
            self.cancel.check()?;
            // ── end pdf_manipulator patch ──
            let page_obj = match editor.source().load_object(page_ref) {
                Ok(o) => o,
                Err(_) => continue,
            };
            if let Object::Dictionary(mut page_dict) = page_obj {
                if let Some(aa) = page_dict.get("AA").cloned() {
                    if let Some(cleaned) = strip_js_from_aa(&aa, editor) {
                        if cleaned.is_empty() {
                            page_dict.remove("AA");
                        } else {
                            page_dict.insert("AA".to_string(), Object::Dictionary(cleaned));
                        }
                        editor.insert_modified(page_ref.id, Object::Dictionary(page_dict));
                        touched = true;
                    }
                }
            }
        }

        if touched {
            result.add_action(
                ConversionAction::new(
                    ActionType::RemovedJavaScript,
                    "Removed JavaScript from /Names, /OpenAction, and /AA entries",
                )
                .with_fixed_error(ErrorCode::JavaScriptNotAllowed),
            );
        }
        Ok(())
    }

    /// Strip the /Encrypt marker from the trailer.
    ///
    /// Safe only when content streams are already accessible — the editor's
    /// `write_full_to_writer` never writes /Encrypt unless `SaveOptions::encryption`
    /// is set, so converted output will be unencrypted as long as the source bytes
    /// were readable (i.e. no password required).
    fn remove_encryption(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        // Probe: if we can read page content the source was decrypted.
        // ── pdf_manipulator patch: the probe opens the page's operators, which decodes its first chunk ──
        if editor.source_mut().page_operators(0).is_err() {
            // ── end pdf_manipulator patch ──
            result.add_error(ConversionError::new(
                ErrorCode::EncryptionNotAllowed,
                "Document content is inaccessible; cannot strip encryption safely",
            ));
            return Ok(());
        }
        // The editor's save path already omits /Encrypt from the new trailer
        // (write_full_to_writer only adds /Encrypt when SaveOptions::encryption is set).
        // No additional mutation is required — just record the action.
        result.add_action(
            ConversionAction::new(
                ActionType::RemovedEncryption,
                "Encryption marker will be absent from the saved output",
            )
            .with_fixed_error(ErrorCode::EncryptionNotAllowed),
        );
        Ok(())
    }

    /// Flatten transparency by re-rendering every page to a raster image via tiny-skia.
    #[cfg(feature = "rendering")]
    fn flatten_transparency(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
        read: &mut Read,
    ) -> Result<()> {
        let flat_bytes = crate::rendering::flatten_to_images(editor.source(), 144)?;
        editor.replace_source_bytes(flat_bytes)?;
        // Another document from here on: it is walked again when a fix asks.
        *read = Read::default();
        result.add_action(
            ConversionAction::new(
                ActionType::FlattenedTransparency,
                "Re-rendered all pages at 144 dpi to eliminate transparency",
            )
            .with_fixed_error(ErrorCode::TransparencyNotAllowed),
        );
        Ok(())
    }

    /// Transparency flattening requires the `rendering` feature.
    #[cfg(not(feature = "rendering"))]
    fn flatten_transparency(
        &self,
        _editor: &mut DocumentEditor,
        result: &mut ConversionResult,
        _read: &mut Read,
    ) -> Result<()> {
        result.add_error(ConversionError::new(
            ErrorCode::TransparencyNotAllowed,
            "Transparency flattening requires the `rendering` feature; use PDF/A-2b or -3b \
             (which allow transparency) or rebuild with --features rendering",
        ));
        Ok(())
    }

    /// Remove /EmbeddedFiles from the /Names dictionary.
    fn remove_embedded_files(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let removed = if let Some((mut names, names_id)) = load_names_for_edit(editor)? {
            if names.remove("EmbeddedFiles").is_some() {
                store_names(editor, names, names_id)?;
                true
            } else {
                false
            }
        } else {
            false
        };

        if removed {
            result.add_action(
                ConversionAction::new(
                    ActionType::RemovedEmbeddedFiles,
                    "Removed /EmbeddedFiles from /Names",
                )
                .with_fixed_error(ErrorCode::EmbeddedFileNotAllowed),
            );
        }
        Ok(())
    }

    /// Add a minimal StructTreeRoot skeleton and /MarkInfo /Marked true to satisfy
    /// the PDF/A-*a Tagged PDF requirements (ISO 19005-2 §6.8).
    fn add_structure(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mut catalog = load_catalog_for_edit(editor)?;

        // Check whether both required entries already exist.
        let has_struct = catalog.contains_key("StructTreeRoot");
        let has_markinfo = catalog
            .get("MarkInfo")
            .and_then(|o| o.as_dict())
            .map(|d| matches!(d.get("Marked"), Some(Object::Boolean(true))))
            .unwrap_or(false);

        if has_struct && has_markinfo {
            return Ok(());
        }

        // /MarkInfo << /Marked true >> — tells viewers this is a tagged PDF.
        if !has_markinfo {
            let mut mark = std::collections::HashMap::new();
            mark.insert("Marked".to_string(), Object::Boolean(true));
            catalog.insert("MarkInfo".to_string(), Object::Dictionary(mark));
        }

        // /StructTreeRoot — minimal skeleton with empty /K children array.
        if !has_struct {
            let mut root_dict = std::collections::HashMap::new();
            root_dict.insert("Type".to_string(), Object::Name("StructTreeRoot".to_string()));
            root_dict.insert("K".to_string(), Object::Array(vec![]));
            let root_id = editor.alloc_id();
            editor.insert_modified(root_id, Object::Dictionary(root_dict));
            catalog.insert(
                "StructTreeRoot".to_string(),
                Object::Reference(ObjectRef::new(root_id, 0)),
            );
        }

        let cat_id = catalog_object_id(editor)?;
        editor.insert_modified(cat_id, Object::Dictionary(catalog));
        result.add_action(
            ConversionAction::new(
                ActionType::AddedStructure,
                "Added /MarkInfo /Marked true and minimal /StructTreeRoot for PDF/A-*a compliance",
            )
            .with_fixed_error(ErrorCode::MissingDocumentStructure),
        );
        Ok(())
    }

    /// Set /Lang on the catalog (default "en").
    fn add_language(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let mut catalog = load_catalog_for_edit(editor)?;
        if !catalog.contains_key("Lang") {
            catalog.insert("Lang".to_string(), Object::text_string("en"));
            let cat_id = catalog_object_id(editor)?;
            editor.insert_modified(cat_id, Object::Dictionary(catalog));
        }
        result.add_action(
            ConversionAction::new(ActionType::AddedLanguage, "Set catalog /Lang to 'en'")
                .with_fixed_error(ErrorCode::MissingLanguage),
        );
        Ok(())
    }

    /// Synthesise a raster /AP N stream for every annotation that lacks one.
    ///
    /// Renders the annotation's bounding rect on its page via the tiny-skia engine,
    /// wraps the PNG pixels as a raw-RGB Image XObject, then embeds it inside a
    /// Form XObject that becomes the /AP /N entry.  All annotations on all pages are
    /// processed in a single call (the `applied` dedup ensures we only reach here once
    /// per `ErrorCode::MissingAppearanceStream`).
    #[cfg(feature = "rendering")]
    fn fix_annotation_appearance(
        &self,
        editor: &mut DocumentEditor,
        _error: &ComplianceError,
        result: &mut ConversionResult,
    ) -> Result<()> {
        use crate::rendering::{render_page_region, RenderOptions};

        let page_count = editor.source_mut().page_count()?;
        let mut fixed = 0usize;

        for page_idx in 0..page_count {
            // ── pdf_manipulator patch ──
            self.cancel.check()?;
            // ── end pdf_manipulator patch ──
            // Collect annotations that are missing an /AP /N entry.
            let page_ref = match editor.source().get_page_ref(page_idx) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let page_obj = match editor.source().load_object(page_ref) {
                Ok(o) => o,
                Err(_) => continue,
            };
            let annots_arr = match page_obj.as_dict().and_then(|d| d.get("Annots")).cloned() {
                Some(a) => match editor.source().resolve_references(&a, 1) {
                    Ok(o) => o,
                    Err(_) => continue,
                },
                None => continue,
            };
            let annots = match annots_arr.as_array() {
                Some(a) => a.clone(),
                None => continue,
            };

            for annot_ref_obj in annots {
                let annot_ref = match annot_ref_obj.as_reference() {
                    Some(r) => r,
                    None => continue,
                };
                let annot_obj = match editor.source().load_object(annot_ref) {
                    Ok(o) => o,
                    Err(_) => continue,
                };
                let annot_dict = match annot_obj.as_dict() {
                    Some(d) => d.clone(),
                    None => continue,
                };

                // Skip if /AP /N already present.
                if let Some(ap) = annot_dict.get("AP") {
                    if let Ok(ap_resolved) = editor.source().resolve_references(ap, 1) {
                        if ap_resolved.as_dict().and_then(|d| d.get("N")).is_some() {
                            continue;
                        }
                    }
                }

                // Parse /Rect.
                let rect = match annot_dict.get("Rect").and_then(|r| r.as_array()) {
                    Some(arr) if arr.len() == 4 => {
                        let nums: Vec<f32> = arr
                            .iter()
                            .filter_map(|o| {
                                o.as_real()
                                    .map(|r| r as f32)
                                    .or_else(|| o.as_integer().map(|i| i as f32))
                            })
                            .collect();
                        if nums.len() == 4 {
                            (nums[0], nums[1], nums[2] - nums[0], nums[3] - nums[1])
                        } else {
                            continue;
                        }
                    },
                    _ => continue,
                };
                let (x, y, w, h) = rect;
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }

                // Render the annotation region.
                let opts = RenderOptions::with_dpi(144);
                let rendered =
                    match render_page_region(editor.source(), page_idx, (x, y, w, h), &opts) {
                        Ok(r) => r,
                        Err(_) => continue,
                    };

                // Decode PNG to raw RGB bytes so we can embed as a /ColorSpace /DeviceRGB image.
                // ── pdf_manipulator patch: the render is a PNG, so no codec is chosen by sniffing ──
                let img = match image::load_from_memory_with_format(&rendered.data, image::ImageFormat::Png) {
                    // ── end pdf_manipulator patch ──
                    Ok(i) => i.to_rgb8(),
                    Err(_) => continue,
                };
                let img_w = img.width();
                let img_h = img.height();
                let raw_rgb: Vec<u8> = img.into_raw();

                // Image XObject.
                let mut img_dict = std::collections::HashMap::new();
                img_dict.insert("Type".to_string(), Object::Name("XObject".to_string()));
                img_dict.insert("Subtype".to_string(), Object::Name("Image".to_string()));
                img_dict.insert("Width".to_string(), Object::Integer(img_w as i64));
                img_dict.insert("Height".to_string(), Object::Integer(img_h as i64));
                img_dict.insert("ColorSpace".to_string(), Object::Name("DeviceRGB".to_string()));
                img_dict.insert("BitsPerComponent".to_string(), Object::Integer(8));
                img_dict.insert("Length".to_string(), Object::Integer(raw_rgb.len() as i64));
                let img_id = editor.alloc_id();
                editor.insert_modified(
                    img_id,
                    // ── pdf_manipulator patch: stream bodies are StreamBody ──
                    Object::stream(img_dict, bytes::Bytes::from(raw_rgb)),
                    // ── end pdf_manipulator patch ──
                );

                // Form XObject: content stream "q W 0 0 H cm /Im Do Q".
                let content = format!("q {} 0 0 {} 0 0 cm /Im Do Q", img_w, img_h);
                let mut res_dict = std::collections::HashMap::new();
                let mut xobj_dict = std::collections::HashMap::new();
                xobj_dict.insert("Im".to_string(), Object::Reference(ObjectRef::new(img_id, 0)));
                res_dict.insert("XObject".to_string(), Object::Dictionary(xobj_dict));
                let mut form_dict = std::collections::HashMap::new();
                form_dict.insert("Type".to_string(), Object::Name("XObject".to_string()));
                form_dict.insert("Subtype".to_string(), Object::Name("Form".to_string()));
                form_dict.insert(
                    "BBox".to_string(),
                    Object::Array(vec![
                        Object::Integer(0),
                        Object::Integer(0),
                        Object::Integer(img_w as i64),
                        Object::Integer(img_h as i64),
                    ]),
                );
                form_dict.insert("Resources".to_string(), Object::Dictionary(res_dict));
                form_dict.insert("Length".to_string(), Object::Integer(content.len() as i64));
                let form_id = editor.alloc_id();
                editor.insert_modified(
                    form_id,
                    // ── pdf_manipulator patch: stream bodies are StreamBody ──
                    Object::stream(form_dict, bytes::Bytes::from(content.into_bytes())),
                    // ── end pdf_manipulator patch ──
                );

                // /AP dict pointing to the Form XObject.
                let mut ap_dict = std::collections::HashMap::new();
                ap_dict.insert("N".to_string(), Object::Reference(ObjectRef::new(form_id, 0)));
                let mut updated_annot = annot_dict;
                updated_annot.insert("AP".to_string(), Object::Dictionary(ap_dict));
                editor.insert_modified(annot_ref.id, Object::Dictionary(updated_annot));
                fixed += 1;
            }
        }

        if fixed > 0 {
            result.add_action(
                ConversionAction::new(
                    ActionType::FixedAnnotation,
                    format!("Generated raster /AP N streams for {} annotation(s)", fixed),
                )
                .with_fixed_error(ErrorCode::MissingAppearanceStream),
            );
        }
        Ok(())
    }

    /// Annotation appearance generation requires the `rendering` feature.
    #[cfg(not(feature = "rendering"))]
    fn fix_annotation_appearance(
        &self,
        _editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let location = error.location.as_deref().unwrap_or("annotation");
        result.add_error(ConversionError::new(
            ErrorCode::MissingAppearanceStream,
            format!(
                "Cannot generate appearance stream for {} — rebuild with \
                 --features rendering to enable annotation appearance synthesis",
                location
            ),
        ));
        Ok(())
    }

    // ── pdf_manipulator patch: a device colour space is fixed only by an output intent of its own space ──
    /// Device colours need an output intent of their space, and an intent the
    /// document has already is not replaced. The one the conversion adds holds
    /// the configured profile (sRGB by default), so a device space of another
    /// colour space stays an error and the file stays unmarked: converting the
    /// colours would change the content.
    fn check_device_colours_covered(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
        read: &mut Read,
    ) -> Result<()> {
        use crate::host::pdfa_graphics::IssueKind;
        let has_intent = load_catalog_for_edit(editor)?.contains_key("OutputIntents");
        let added = self.config.icc_profile.as_deref().map_or(3, icc_channel_count);
        for issue in &self.walked(editor, read)?.issues {
            if issue.kind != IssueKind::DeviceColour {
                continue;
            }
            let covered = !has_intent
                && match issue.device {
                    Some("DeviceCMYK") => added == 4,
                    Some("DeviceRGB") => added == 3,
                    _ => true,
                };
            if !covered {
                result.add_error(ConversionError::new(ErrorCode::DeviceColorWithoutIntent, issue.message.clone()));
            }
        }
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    // ── pdf_manipulator patch: what graphics rules forbid in a dictionary is removed or reset ──
    /// Applies the fixes of the graphics and font rules (`host::pdfa_graphics`)
    /// of one kind: the keys PDF/A forbids in a graphics state, a halftone, an
    /// image, a form or a font descriptor are removed, an intent that is none
    /// is reset, a CIDToGIDMap that is missing is written. A rule broken in a
    /// content stream, a glyph or the data of an image has no fix, so it is an
    /// error and the file is not marked.
    fn fix_graphics(
        &self,
        editor: &mut DocumentEditor,
        result: &mut ConversionResult,
        read: &mut Read,
        kind: crate::host::pdfa_graphics::IssueKind,
        code: ErrorCode,
    ) -> Result<()> {
        use crate::host::pdfa_graphics::apply;
        for issue in &self.walked(editor, read)?.issues {
            if issue.kind != kind {
                continue;
            }
            match &issue.patch {
                Some(patch) if apply(editor, patch) => result.add_action(
                    ConversionAction::new(ActionType::FixedGraphics, issue.message.clone()).with_fixed_error(code),
                ),
                _ => result.add_error(ConversionError::new(code, issue.message.clone())),
            }
        }
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    // ── pdf_manipulator patch: a PDF/A identification of another level is rewritten ──
    /// Rewrites the PDF/A identification of the metadata to the level of the
    /// conversion (part, conformance, and without the `amd` and `corr` of the
    /// old claim). An identification the packet writes so that it cannot be
    /// rewritten is an error, so the file is not marked.
    fn rewrite_pdfa_identification(&self, editor: &mut DocumentEditor, result: &mut ConversionResult) -> Result<()> {
        use crate::host::xmp_identification::{rewrite, Rewritten};
        let unfixed = |result: &mut ConversionResult, reason: &str| {
            result.add_error(ConversionError::new(ErrorCode::InvalidPdfaIdentification, reason.to_string()));
        };
        let catalog = load_catalog_for_edit(editor)?;
        let Some(metadata_ref) = catalog.get("Metadata").and_then(|o| o.as_reference()) else {
            unfixed(result, "The document has no XMP metadata to rewrite the PDF/A identification in");
            return Ok(());
        };
        let current = editor.get_modified(metadata_ref.id).cloned().or_else(|| editor.source().load_object(metadata_ref).ok());
        let Some(Object::Stream { dict: mut stream_dict, body }) = current else {
            unfixed(result, "The XMP metadata is not a stream");
            return Ok(());
        };
        match rewrite(&stream_dict, &body, self.level.xmp_part(), self.level.xmp_conformance()) {
            Rewritten::Done(bytes) => {
                stream_dict.insert("Length".to_string(), Object::Integer(bytes.len() as i64));
                // Remove any compression filter — PDF/A requires plaintext XMP.
                stream_dict.remove("Filter");
                stream_dict.remove("DecodeParms");
                editor.insert_modified(metadata_ref.id, Object::stream(stream_dict, bytes));
                result.add_action(
                    ConversionAction::new(
                        ActionType::RewrotePdfaIdentification,
                        format!(
                            "Rewrote the PDF/A identification as PDF/A-{}{}",
                            self.level.xmp_part(),
                            self.level.xmp_conformance().to_lowercase()
                        ),
                    )
                    .with_fixed_error(ErrorCode::InvalidPdfaIdentification),
                );
            },
            Rewritten::Unchanged => unfixed(result, "The PDF/A identification is not written so that it can be rewritten"),
            Rewritten::Unreadable => unfixed(result, "The XMP metadata cannot be read as XML"),
        }
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    // ── pdf_manipulator patch: annotations, forms and actions PDF/A forbids are fixed or refused ──
    /// Fixes the annotations of the document as far as PDF/A lets them be
    /// fixed (`host::pdfa_fixes`); what cannot be fixed is an error, so the
    /// file is not marked.
    fn fix_annotations(&self, editor: &mut DocumentEditor, result: &mut ConversionResult) -> Result<()> {
        let outcome = crate::host::pdfa_fixes::fix_annotations(editor, &self.cancel)?;
        Self::record(outcome, ErrorCode::InvalidAnnotation, result);
        Ok(())
    }

    /// Records what a pass of `host::pdfa_fixes` did as fixes of `code`, and
    /// what it refused as errors.
    fn record(outcome: crate::host::pdfa_fixes::Outcome, code: ErrorCode, result: &mut ConversionResult) {
        for (action_type, description) in outcome.done {
            result.add_action(ConversionAction::new(action_type, description).with_fixed_error(code));
        }
        for reason in outcome.refused {
            result.add_error(ConversionError::new(code, reason));
        }
    }
    // ── end pdf_manipulator patch ──

    // ── pdf_manipulator patch: an annotation with no appearance is given one ──
    /// Give every annotation that lacks a normal appearance one
    /// (`host::appearance_fill`); one that cannot be given it is an error, so
    /// the file is not marked.
    #[cfg(feature = "rendering")]
    fn fill_annotation_appearances(
        &self,
        editor: &mut DocumentEditor,
        _error: &ComplianceError,
        result: &mut ConversionResult,
    ) -> Result<()> {
        let filled = crate::host::appearance_fill::fill_missing_appearances(editor, &self.cancel)?;
        if filled.added > 0 {
            result.add_action(
                ConversionAction::new(
                    ActionType::FixedAnnotation,
                    format!("Gave {} annotation(s) a normal appearance", filled.added),
                )
                .with_fixed_error(ErrorCode::InvalidAnnotation),
            );
        }
        for reason in filled.refused {
            result.add_error(ConversionError::new(ErrorCode::InvalidAnnotation, reason));
        }
        Ok(())
    }

    /// An appearance is drawn with the rendering feature's generator and fonts.
    #[cfg(not(feature = "rendering"))]
    fn fill_annotation_appearances(
        &self,
        _editor: &mut DocumentEditor,
        error: &ComplianceError,
        result: &mut ConversionResult,
    ) -> Result<()> {
        result.add_error(ConversionError::new(
            ErrorCode::InvalidAnnotation,
            format!("Cannot automatically fix: {}", error.message),
        ));
        Ok(())
    }
    // ── end pdf_manipulator patch ──

    /// Generate XMP metadata for PDF/A.
    fn generate_xmp_metadata(&self) -> String {
        self.generate_xmp_metadata_with("")
    }

    /// [`generate_xmp_metadata`](Self::generate_xmp_metadata) with the
    /// `rdf:Description` elements `mirrored` after the identification: the
    /// entries of the information dictionary, which PDF/A-1 holds to the packet
    /// (6.7.3).
    fn generate_xmp_metadata_with(&self, mirrored: &str) -> String {
        format!(
            r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
        xmlns:dc="http://purl.org/dc/elements/1.1/"
        xmlns:pdf="http://ns.adobe.com/pdf/1.3/"
        xmlns:xmp="http://ns.adobe.com/xap/1.0/"
        xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/">
      <pdfaid:part>{}</pdfaid:part>
      <pdfaid:conformance>{}</pdfaid:conformance>
      <dc:format>application/pdf</dc:format>
    </rdf:Description>
{}  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#,
            self.level.xmp_part(),
            self.level.xmp_conformance(),
            mirrored
        )
    }

    /// Get the sRGB ICC profile data.
    pub fn get_srgb_icc_profile() -> &'static [u8] {
        // ── pdf_manipulator patch: the output intent profile has a permissive licence ──
        // sRGB-v2-magic.icc of saucecontrol/Compact-ICC-Profiles, CC0; its
        // checksum is pinned in the package's tool/notices/notices.toml.
        include_bytes!("srgb_v2_magic.icc")
        // ── end pdf_manipulator patch ──
    }
}

/// Resolve the catalog's object ID from the trailer `/Root` entry.
fn catalog_object_id(editor: &DocumentEditor) -> Result<u32> {
    use crate::error::Error;
    editor
        .source()
        .trailer()
        .as_dict()
        .and_then(|d| d.get("Root"))
        .and_then(|r| r.as_reference())
        .map(|r| r.id)
        .ok_or_else(|| Error::InvalidPdf("Trailer missing /Root reference".to_string()))
}

/// Load the catalog dictionary for editing.
///
/// Prefers any already-staged version in `editor.modified_objects` so that
/// multiple fix methods in the same conversion run compose correctly.
fn load_catalog_for_edit(
    editor: &mut DocumentEditor,
) -> Result<std::collections::HashMap<String, Object>> {
    use crate::error::Error;
    let catalog_id = catalog_object_id(editor)?;
    if let Some(staged) = editor.get_modified(catalog_id) {
        if let Some(d) = staged.as_dict() {
            return Ok(d.clone());
        }
    }
    editor
        .source()
        .load_object(ObjectRef::new(catalog_id, 0))?
        .as_dict()
        .cloned()
        .ok_or_else(|| Error::InvalidPdf("Catalog is not a dictionary".to_string()))
}

/// Load the /Names dictionary for editing, returning `(dict, indirect_id)`.
///
/// `indirect_id == 0` signals the Names dict is inline in the catalog; callers
/// must use `store_names` which routes to `load_catalog_for_edit` in that case.
fn load_names_for_edit(
    editor: &mut DocumentEditor,
) -> Result<Option<(std::collections::HashMap<String, Object>, u32)>> {
    let catalog = load_catalog_for_edit(editor)?;
    let names_obj = match catalog.get("Names") {
        Some(o) => o.clone(),
        None => return Ok(None),
    };
    match names_obj {
        Object::Reference(r) => {
            let id = r.id;
            if let Some(staged) = editor.get_modified(id) {
                if let Some(d) = staged.as_dict() {
                    return Ok(Some((d.clone(), id)));
                }
            }
            match editor.source().load_object(r) {
                Ok(Object::Dictionary(d)) => Ok(Some((d, id))),
                _ => Ok(None),
            }
        },
        Object::Dictionary(d) => Ok(Some((d, 0))),
        _ => Ok(None),
    }
}

/// Persist a (possibly modified) Names dict back to the editor.
///
/// When `names_id == 0` the dict was inline; it is re-embedded into the catalog.
/// When the dict is empty after removals the /Names entry is dropped entirely.
fn store_names(
    editor: &mut DocumentEditor,
    names: std::collections::HashMap<String, Object>,
    names_id: u32,
) -> Result<()> {
    if names_id == 0 {
        let mut catalog = load_catalog_for_edit(editor)?;
        if names.is_empty() {
            catalog.remove("Names");
        } else {
            catalog.insert("Names".to_string(), Object::Dictionary(names));
        }
        let cat_id = catalog_object_id(editor)?;
        editor.insert_modified(cat_id, Object::Dictionary(catalog));
    } else if names.is_empty() {
        // Remove the /Names reference from catalog.
        let mut catalog = load_catalog_for_edit(editor)?;
        catalog.remove("Names");
        let cat_id = catalog_object_id(editor)?;
        editor.insert_modified(cat_id, Object::Dictionary(catalog));
    } else {
        editor.insert_modified(names_id, Object::Dictionary(names));
    }
    Ok(())
}

/// Returns true if the given object (direct or reference) is a JavaScript action.
fn action_is_javascript(obj: Option<&Object>, editor: &DocumentEditor) -> bool {
    let Some(action) = obj else { return false };
    let resolved = match action {
        Object::Reference(r) => editor.source().load_object(*r).unwrap_or(Object::Null),
        other => other.clone(),
    };
    matches!(
        resolved
            .as_dict()
            .and_then(|d| d.get("S"))
            .and_then(|o| o.as_name()),
        Some("JavaScript")
    )
}

/// Remove all /AA sub-actions whose /S is /JavaScript.
///
/// Returns `Some(cleaned_dict)` if anything was removed, `None` if unchanged.
fn strip_js_from_aa(
    aa: &Object,
    editor: &DocumentEditor,
) -> Option<std::collections::HashMap<String, Object>> {
    let aa_dict = match aa {
        Object::Reference(r) => editor.source().load_object(*r).ok()?.as_dict()?.clone(),
        Object::Dictionary(d) => d.clone(),
        _ => return None,
    };
    let before = aa_dict.len();
    let mut out = aa_dict;
    out.retain(|_, action_obj| {
        let resolved = match action_obj {
            Object::Reference(r) => editor.source().load_object(*r).unwrap_or(Object::Null),
            other => other.clone(),
        };
        !matches!(
            resolved
                .as_dict()
                .and_then(|d| d.get("S"))
                .and_then(|o| o.as_name()),
            Some("JavaScript")
        )
    });
    if out.len() != before {
        Some(out)
    } else {
        None
    }
}

/// Walk every page's /Resources/Font dict and the fonts the walk over what the
/// pages draw showed (`shown`), and return `(object_id, font_dict)` for each
/// indirect font object, by its /BaseFont.
///
/// Used by the embedding fixes to locate exactly the objects that need a
/// FontFile2 stream.
#[cfg(feature = "rendering")]
fn collect_font_objects(
    doc: &mut PdfDocument,
    shown: &[crate::host::pdfa_graphics::ShownFont],
    // ── pdf_manipulator patch: polled before each page ──
    cancel: &crate::cancel::CancelCheck,
    // ── end pdf_manipulator patch ──
) -> Result<FontObjects> {
    #[cfg(test)]
    doc.content_walks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let page_count = doc.page_count()?;
    // ── pdf_manipulator patch: one tree walk, not one per page ──
    let page_refs = doc.all_page_refs().unwrap_or_default();
    // ── end pdf_manipulator patch ──
    use crate::host::pdfa_graphics::{Key, Loc};
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    // Each inline font's place, with its name and its index in that name's list.
    let mut inline: std::collections::HashMap<(u32, Vec<Key>), (String, usize)> = std::collections::HashMap::new();
    let mut found = FontObjects::new();

    for idx in 0..page_count {
        // ── pdf_manipulator patch: a cancel stops the walk before the next page ──
        cancel.check()?;
        let page_ref = match page_refs.get(idx) {
            Some(r) => *r,
            None => continue,
        };
        // ── end pdf_manipulator patch ──
        let page_obj = match doc.load_object(page_ref) {
            Ok(o) => o,
            Err(_) => continue,
        };
        // Where the resources, then their fonts, are written: in the object
        // that holds them, or in one of their own.
        let page = Loc { root: Some(page_ref), path: Vec::new() };
        let Some((resources, at)) = entry_of(doc, &page_obj, &page, "Resources") else {
            continue;
        };
        let Some((font_map, at)) = entry_of(doc, &resources, &at, "Font") else {
            continue;
        };
        let Some(fonts) = font_map.as_dict() else {
            continue;
        };
        // In name order, so that the ids a conversion takes are the same every time.
        let mut names: Vec<&String> = fonts.keys().collect();
        names.sort_unstable();
        for name in names {
            let entry = &fonts[name];
            let found_font = match entry.as_reference() {
                Some(r) => {
                    if !seen.insert(r.id) {
                        continue;
                    }
                    doc.load_object(r).ok().map(|object| (FontAt::Object(r.id), object))
                },
                None => {
                    let mut path = at.path.clone();
                    path.push(Key::Name(name.clone()));
                    let Some(root) = at.root else {
                        continue;
                    };
                    if inline.contains_key(&(root.id, path.clone())) {
                        continue;
                    }
                    Some((FontAt::Inline { at: Loc { root: at.root, path }, codes: [0; 4] }, entry.clone()))
                },
            };
            let Some((font_at, object)) = found_font else {
                continue;
            };
            let Some(fd) = object.as_dict() else {
                continue;
            };
            let base_font = fd.get("BaseFont").and_then(|o| o.as_name()).unwrap_or("").to_string();
            let listed = found.entry(base_font.clone()).or_default();
            if let FontAt::Inline { at, .. } = &font_at {
                if let Some(root) = at.root {
                    inline.insert((root.id, at.path.clone()), (base_font, listed.len()));
                }
            }
            listed.push((font_at, fd.clone()));
        }
    }
    // The fonts shown from anywhere a page draws, its annotations and what it
    // inherits included.
    for font in shown {
        let Some(dict) = font.object.as_dict() else {
            continue;
        };
        let Some(name) = dict.get("BaseFont").and_then(|o| o.as_name()) else {
            continue;
        };
        if let Some(id) = font.id {
            if seen.insert(id.id) {
                found.entry(name.to_string()).or_default().push((FontAt::Object(id.id), dict.clone()));
            }
            continue;
        }
        let Some(root) = font.at.root else {
            continue;
        };
        let key = (root.id, font.at.path.clone());
        match inline.get(&key) {
            Some((name, index)) => {
                if let Some((FontAt::Inline { codes, .. }, _)) = found.get_mut(name).and_then(|l| l.get_mut(*index)) {
                    *codes = font.codes;
                }
            },
            None => {
                let listed = found.entry(name.to_string()).or_default();
                inline.insert(key, (name.to_string(), listed.len()));
                listed.push((FontAt::Inline { at: font.at.clone(), codes: font.codes }, dict.clone()));
            },
        }
    }
    Ok(found)
}

/// The entry `key` of the dictionary `of`, which is written at `at`, with where
/// the entry is written.
#[cfg(feature = "rendering")]
fn entry_of(
    doc: &mut PdfDocument,
    of: &Object,
    at: &crate::host::pdfa_graphics::Loc,
    key: &str,
) -> Option<(Object, crate::host::pdfa_graphics::Loc)> {
    use crate::host::pdfa_graphics::{Key, Loc};
    let value = of.as_dict()?.get(key)?;
    Some(match value.as_reference() {
        Some(r) => (doc.load_object(r).ok()?, Loc { root: Some(r), path: Vec::new() }),
        None => {
            let mut path = at.path.clone();
            path.push(Key::Name(key.to_string()));
            (value.clone(), Loc { root: at.root, path })
        },
    })
}


/// Parse the number of colorant channels from an ICC profile header (bytes 16–19).
/// Falls back to 3 (sRGB) when the profile is too short or the color space is unknown.
fn icc_channel_count(icc: &[u8]) -> i32 {
    // ICC.1 §7.2.6: colour space field is a 4-byte ASCII string at offset 16.
    if icc.len() < 20 {
        return 3;
    }
    match &icc[16..20] {
        b"XYZ " | b"Lab " | b"RGB " | b"Luv " | b"YCbr" | b"Yxy " => 3,
        b"CMYK" => 4,
        b"GRAY" => 1,
        b"HSV " | b"HLS " => 3,
        b"CMY " => 3,
        b"2CLR" => 2,
        b"3CLR" => 3,
        b"4CLR" => 4,
        b"5CLR" => 5,
        b"6CLR" => 6,
        b"7CLR" => 7,
        b"8CLR" => 8,
        _ => 3,
    }
}

// ── pdf_manipulator patch: a font with no program is embedded from the executor's font env, never from the machine ──
/// The face bytes of the font env that may stand in for `font_name` in a file
/// that must carry its fonts: a family of `PdfConfig.fonts` by name, or the
/// standard face of a name with the metrics of a standard font. `None` when
/// the env has none, which leaves the font unembedded and the conversion
/// refused.
#[cfg(feature = "rendering")]
fn load_env_font_bytes(font_name: &str) -> Option<(Vec<u8>, String)> {
    let db = crate::host::font_env::current().db();
    let id = db.resolve_exact(font_name)?;
    let mut result: Option<Vec<u8>> = None;
    db.with_face_data(id, |data, _index| {
        // No data is a face that could not be loaded.
        if !data.is_empty() {
            result = Some(data.to_vec());
        }
    });
    Some((result?, db.face_name(id)))
}
// ── end pdf_manipulator patch ──

// ── pdf_manipulator patch: a substitute face never changes a font's advances ──
/// The first code `shown` draws whose width in the file's `/Widths` differs
/// from the advance of `face` for its character by more than one unit of 1000.
#[cfg(feature = "rendering")]
fn advance_difference(
    face: &[u8],
    codes: &crate::host::font_embed::Codes,
    shown: &[u64; 4],
    widths: Option<&[f32]>,
    first_char: Option<u32>,
) -> bool {
    // Without `/Widths` there is nothing to differ, and no face to parse.
    let Some(widths) = widths else { return false };
    let Ok(font) = crate::fonts::TrueTypeFont::parse(face) else { return false };
    let first = first_char.unwrap_or(0) as usize;
    (0..=255u8)
        .filter(|&code| shown[usize::from(code >> 6)] >> (code & 63) & 1 == 1)
        .any(|code| {
            let in_file = usize::from(code).checked_sub(first).and_then(|i| widths.get(i));
            let in_face = codes[usize::from(code)]
                .and_then(|ch| font.glyph_id(ch as u32))
                .map(|gid| font.glyph_width(gid));
            in_file.zip(in_face).is_some_and(|(&file, face)| (file - f32::from(face)).abs() > 1.0)
        })
}

/// The width in thousandths of the em the file gives each code the stand-in
/// embeds: its `/Widths` entry, else `/MissingWidth` for a code the content
/// draws, else the face's own advance for one it does not.
#[cfg(feature = "rendering")]
fn file_widths(
    doc: &PdfDocument,
    dict: &std::collections::HashMap<String, Object>,
    info: &crate::fonts::FontInfo,
    shown: Option<&[u64; 4]>,
    codes: &crate::host::font_embed::Codes,
    face: &[u8],
) -> [f32; 256] {
    let missing = dict
        .get("FontDescriptor")
        .and_then(|d| doc.resolve_object(d).ok())
        .and_then(|d| d.as_dict()?.get("MissingWidth").cloned())
        .and_then(|w| w.as_real().or_else(|| w.as_integer().map(|i| i as f64)))
        .unwrap_or(0.0) as f32;
    let font = crate::fonts::TrueTypeFont::parse(face).ok();
    let first = info.first_char.unwrap_or(0) as usize;
    std::array::from_fn(|code| {
        let stated = code
            .checked_sub(first)
            .and_then(|i| info.widths.as_ref()?.get(i).copied())
            .filter(|w| *w >= 0.0);
        if let Some(width) = stated {
            return width;
        }
        if shown.is_some_and(|set| set[code >> 6] >> (code & 63) & 1 == 1) {
            return missing;
        }
        codes[code]
            .zip(font.as_ref())
            .and_then(|(ch, font)| font.glyph_id(ch as u32).map(|gid| f32::from(font.glyph_width(gid))))
            .unwrap_or(missing)
    })
}

/// The face of the nearest style of `font_name`'s family, with its name: for a
/// family a bundled face stands for (Arial, Helvetica, Times, Courier and their
/// kin) in a weight or a width the twin lacks, when the file states the widths.
/// `None` for any other family, for a font object whose descriptor says
/// Symbolic or Script (ISO 32000-1 Table 123, bits 3 and 4), and for one with
/// no `/Widths`.
#[cfg(feature = "rendering")]
fn load_nearest_font_bytes(
    font_name: &str,
    objects: &[(FontAt, std::collections::HashMap<String, Object>)],
    doc: &PdfDocument,
) -> Option<(Vec<u8>, String)> {
    const SYMBOLIC_OR_SCRIPT: i64 = 4 | 8;
    let resolved = |object: &Object| doc.resolve_object(object).ok();
    let text_with_widths = objects.iter().all(|(_, dict)| {
        let stated = dict.get("Widths").and_then(resolved).is_some_and(|w| w.as_array().is_some());
        let flags = dict
            .get("FontDescriptor")
            .and_then(resolved)
            .and_then(|d| d.as_dict().and_then(|d| d.get("Flags").and_then(Object::as_integer)));
        stated && flags.map_or(true, |f| f & SYMBOLIC_OR_SCRIPT == 0)
    });
    if !text_with_widths || !crate::host::font_env::is_of_a_bundled_family(font_name) {
        return None;
    }
    let db = crate::host::font_env::current().db();
    let id = db.resolve(font_name)?;
    let mut result = None;
    db.with_face_data(id, |data, _index| {
        if !data.is_empty() {
            result = Some(data.to_vec());
        }
    });
    Some((result?, db.face_name(id)))
}
// ── end pdf_manipulator patch ──

/// Build a new FontDescriptor dict pointing to `ff_id` as /FontFile2.
///
/// Reads as many metrics as possible from `font_dict` (/Ascent, /Descent, etc.)
/// and fills sensible defaults for anything missing.
#[cfg(feature = "rendering")]
fn build_font_descriptor(
    editor: &mut DocumentEditor,
    font_dict: &std::collections::HashMap<String, Object>,
    ff_id: u32,
) -> u32 {
    let base_font = font_dict
        .get("BaseFont")
        .and_then(|o| o.as_name())
        .unwrap_or("Unknown")
        .to_string();
    let mut d = std::collections::HashMap::new();
    d.insert("Type".to_string(), Object::Name("FontDescriptor".to_string()));
    d.insert("FontName".to_string(), Object::Name(base_font));
    d.insert("Flags".to_string(), Object::Integer(32)); // Nonsymbolic
    d.insert("ItalicAngle".to_string(), Object::Integer(0));
    d.insert("Ascent".to_string(), Object::Integer(800));
    d.insert("Descent".to_string(), Object::Integer(-200));
    d.insert("CapHeight".to_string(), Object::Integer(700));
    d.insert("StemV".to_string(), Object::Integer(80));
    d.insert(
        "FontBBox".to_string(),
        Object::Array(vec![
            Object::Integer(-100),
            Object::Integer(-200),
            Object::Integer(1000),
            Object::Integer(800),
        ]),
    );
    d.insert("FontFile2".to_string(), Object::Reference(ObjectRef::new(ff_id, 0)));
    let id = editor.alloc_id();
    editor.insert_modified(id, Object::Dictionary(d));
    id
}

// ── pdf_manipulator patch: the packet is read as XML events and copied in pieces, never held as text ──
/// The `rdf:Description` that carries the PDF/A identification.
fn pdfaid_block(part: &str, conformance: &str) -> String {
    format!(
        "    <rdf:Description rdf:about=\"\" \
xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\">\n\
      <pdfaid:part>{part}</pdfaid:part>\n\
      <pdfaid:conformance>{conformance}</pdfaid:conformance>\n\
    </rdf:Description>\n"
    )
}

/// Counts the bytes read through it.
struct Counted<R> {
    inner: R,
    bytes: u64,
}

impl<R: std::io::Read> std::io::Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }
}

/// What [`splice_before_rdf_close`] made of a packet.
enum Spliced {
    /// The packet has no `</rdf:RDF>` end tag or cannot be read.
    Unreadable,
    /// The packet already holds everything that was to be added.
    Unchanged,
    /// The packet already has properties of the identification schema, so an
    /// identification block would say it twice.
    Identified,
    /// The packet with the blocks added.
    Patched(bytes::Bytes),
}

/// The decoded packet of the metadata stream `dict`/`body` with the
/// identification `block`, when one is given, and the PDF/UA extension schema,
/// when the packet uses PDF/UA identification properties and does not describe
/// them, ahead of its last `</rdf:RDF>` end tag, and nothing else changed. The
/// packet is read three times as the stream decodes: by `extractors::xmp`, for
/// the namespaces it uses and describes; as XML events, for where that end tag
/// begins and how long the packet is; and once to copy it around the blocks
/// into a buffer of exactly the patched size.
fn splice_before_rdf_close(
    dict: &std::collections::HashMap<String, Object>,
    body: &crate::object::StreamBody,
    identification: Option<&str>,
    identifies: bool,
) -> Result<Spliced> {
    use crate::error::Error;
    use crate::extractors::xmp::XmpExtractor;
    use crate::host::xmp_schemas::{pdfua_extension_block, PDFUA_NAMESPACE};
    use quick_xml::events::Event;
    use std::io::Read;

    let open = || crate::decoders::stream::reader_in(dict, body.origin(), || body.raw_reader());
    let Ok(decoded) = open() else { return Ok(Spliced::Unreadable) };
    let Some(packet) = XmpExtractor::read_packet(std::io::BufReader::with_capacity(64 * 1024, decoded)) else {
        return Ok(Spliced::Unreadable);
    };
    let Ok(decoded) = open() else { return Ok(Spliced::Unreadable) };
    let counted = Counted { inner: decoded, bytes: 0 };
    let mut reader = quick_xml::Reader::from_reader(std::io::BufReader::with_capacity(64 * 1024, counted));
    let mut event = Vec::new();
    let mut close = None;
    loop {
        event.clear();
        let at = reader.buffer_position();
        match reader.read_event_into(&mut event) {
            Ok(Event::End(end)) if end.name().as_ref() == "rdf:RDF" => close = Some(at),
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {},
        }
    }
    let Some(close) = close else { return Ok(Spliced::Unreadable) };
    if identifies && packet.property_namespaces.contains_key(crate::host::xmp_schemas::PDFA_ID_NAMESPACE) {
        return Ok(Spliced::Identified);
    }
    drop(event);
    let mut block = identification.unwrap_or_default().to_string();
    if packet.property_namespaces.contains_key(PDFUA_NAMESPACE) && !packet.extension_namespaces.contains(PDFUA_NAMESPACE)
    {
        block.push_str(&pdfua_extension_block());
    }
    if block.is_empty() {
        return Ok(Spliced::Unchanged);
    }
    let block = block.as_bytes();
    let mut rest = reader.into_inner();
    if std::io::copy(&mut rest, &mut std::io::sink()).is_err() {
        return Ok(Spliced::Unreadable);
    }
    let size = usize::try_from(rest.get_ref().bytes)
        .ok()
        .and_then(|n| n.checked_add(block.len()))
        .ok_or_else(|| Error::Decode("The XMP packet is too long to patch".to_string()))?;
    let mut patched = Vec::new();
    patched
        .try_reserve_exact(size)
        .map_err(|_| Error::Decode(format!("Unable to allocate {size} bytes for the XMP packet")))?;
    let Ok(mut decoded) = open() else { return Ok(Spliced::Unreadable) };
    let copied = std::io::copy(&mut decoded.by_ref().take(close), &mut patched).and_then(|_| {
        patched.extend_from_slice(block);
        std::io::copy(&mut decoded, &mut patched)
    });
    Ok(match copied {
        Ok(_) => Spliced::Patched(bytes::Bytes::from(patched)),
        Err(_) => Spliced::Unreadable,
    })
}
// ── end pdf_manipulator patch ──

/// Quick conversion function for common use cases.
///
/// # Example
///
/// ```ignore
/// use pdf_oxide::compliance::{convert_to_pdf_a, PdfALevel};
///
/// let result = convert_to_pdf_a(&mut document, PdfALevel::A2b)?;
/// if result.success {
///     println!("Conversion successful");
/// }
/// ```
pub fn convert_to_pdf_a(document: &mut PdfDocument, level: PdfALevel) -> Result<ConversionResult> {
    PdfAConverter::new(level).convert(document)
}

/// Standard-14 PostScript font names that have no open-source equivalent
/// reachable from `SYSTEM_FONTDB` / URW Base35 and therefore cannot be
/// embedded by `embed_font`. Issue #451.
///
/// `Symbol` is the headline case — its glyph repertoire is symbolic
/// (Greek letters, math operators, arrows), not Latin, and URW++'s
/// closest analogue (`StandardSymbolsPS`) doesn't ship in the standard
/// `urw-base35-fonts` distribution. ZapfDingbats is not in this list: the
/// bundled Dingbats face stands in for it.
const KNOWN_UNEMBEDDABLE_FONTS: &[&str] = &["Symbol"];

/// Move `FontNotEmbedded` errors whose location names a known-
/// unembeddable standard-14 font into the `warnings` vector, and flip
/// `is_compliant` if doing so leaves no remaining errors. The user
/// still sees that the font wasn't embedded — just not as a hard fail.
fn downgrade_known_unembeddable_fonts(validation: &mut crate::compliance::types::ValidationResult) {
    use crate::compliance::types::{ComplianceWarning, ErrorCode, WarningCode};

    let (downgraded, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut validation.errors)
        .into_iter()
        .partition(|e| {
            e.code == ErrorCode::FontNotEmbedded
                && e.location
                    .as_deref()
                    .is_some_and(is_known_unembeddable_font)
        });

    validation.errors = kept;
    for err in downgraded {
        let mut warning = ComplianceWarning::new(
            WarningCode::KnownUnembeddableFont,
            format!(
                "{} (downgraded from error per #451 — no open-source equivalent available)",
                err.message
            ),
        );
        if let Some(loc) = err.location {
            warning = warning.with_location(loc);
        }
        validation.warnings.push(warning);
    }

    if validation.errors.is_empty() {
        validation.is_compliant = true;
    }
}

/// Exact-match (with subset-prefix tolerance) check that a font's
/// PostScript name is one of the known-unembeddable Standard14 fonts.
///
/// PDF subset fonts use the `ABCDEF+FontName` convention (six tag chars,
/// plus sign, base name). We accept either the exact base name or a
/// `+BaseName` suffix; plain substring matching would mis-match
/// arbitrary fonts like `MySymbolFont` or `ZapfDingbatsITC`.
fn is_known_unembeddable_font(name: &str) -> bool {
    KNOWN_UNEMBEDDABLE_FONTS
        .iter()
        .any(|&base| name == base || name.split('+').next_back() == Some(base))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversion_config_default() {
        let config = ConversionConfig::default();
        assert!(config.embed_fonts);
        assert!(config.remove_javascript);
        assert!(config.remove_encryption);
        assert!(config.flatten_transparency);
    }

    #[test]
    fn downgrade_symbol_font_to_warning() {
        // Issue #451: a `FontNotEmbedded` error for the standard-14
        // `Symbol` font (which has no open-source equivalent) gets moved
        // from `errors` to `warnings`, and the validation flips to
        // compliant if it was the sole remaining error.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult, WarningCode};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'Symbol' not embedded")
                .with_location("Symbol"),
        );
        v.is_compliant = false;

        downgrade_known_unembeddable_fonts(&mut v);

        assert!(v.errors.is_empty(), "Symbol error should have been moved");
        assert_eq!(v.warnings.len(), 1, "exactly one warning should be emitted");
        assert_eq!(v.warnings[0].code, WarningCode::KnownUnembeddableFont);
        assert!(
            v.is_compliant,
            "validation should flip to compliant once the only remaining error was downgraded"
        );
    }

    #[test]
    fn downgrade_does_not_mask_other_font_errors() {
        // Non-Symbol font-not-embedded errors stay as errors and the
        // result remains non-compliant.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'Helvetica' not embedded")
                .with_location("Helvetica"),
        );
        v.is_compliant = false;

        downgrade_known_unembeddable_fonts(&mut v);

        assert_eq!(v.errors.len(), 1, "non-Symbol error should stay");
        assert!(v.warnings.is_empty(), "no warning should be emitted");
        assert!(!v.is_compliant, "still non-compliant");
    }

    #[test]
    fn downgrade_keeps_zapf_dingbats_an_error() {
        // The bundled face stands in for ZapfDingbats, so an unembedded one
        // is a failure like any other font.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'ZapfDingbats' not embedded")
                .with_location("ZapfDingbats"),
        );
        v.is_compliant = false;

        downgrade_known_unembeddable_fonts(&mut v);

        assert_eq!(v.errors.len(), 1);
        assert!(!v.is_compliant);
    }

    #[test]
    fn downgrade_accepts_subset_prefix() {
        // PDF subset fonts use the `ABCDEF+FontName` six-tag-char prefix
        // convention (ISO 32000-1 §9.6.4). The downgrader must match
        // these as the underlying Standard14 font.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'ABCDEF+Symbol' not embedded")
                .with_location("ABCDEF+Symbol"),
        );
        v.is_compliant = false;

        downgrade_known_unembeddable_fonts(&mut v);
        assert!(v.errors.is_empty(), "subset-prefixed Symbol must downgrade");
        assert_eq!(v.warnings.len(), 1);
        assert!(v.is_compliant);
    }

    #[test]
    fn downgrade_rejects_substring_match() {
        // Names that merely _contain_ "Symbol" or "ZapfDingbats" as a
        // substring must NOT match — `MySymbolFont`, `ZapfDingbatsITC`,
        // etc. are arbitrary fonts unrelated to the unembeddable
        // Standard14 set.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'MySymbolFont' not embedded")
                .with_location("MySymbolFont"),
        );
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'ZapfDingbatsITC' not embedded")
                .with_location("ZapfDingbatsITC"),
        );
        v.is_compliant = false;

        downgrade_known_unembeddable_fonts(&mut v);
        assert_eq!(v.errors.len(), 2, "neither bogus name should be downgraded");
        assert!(v.warnings.is_empty());
        assert!(!v.is_compliant);
    }

    #[test]
    fn downgrade_propagates_location_to_warning() {
        // Copilot review #463: dropping `err.location` when downgrading
        // strips structured context callers may rely on. Propagate it.
        use crate::compliance::types::{ComplianceError, ErrorCode, ValidationResult};

        let mut v = ValidationResult::new(PdfALevel::A1b);
        v.errors.push(
            ComplianceError::new(ErrorCode::FontNotEmbedded, "font 'Symbol' not embedded")
                .with_location("ABCDEF+Symbol"),
        );

        downgrade_known_unembeddable_fonts(&mut v);
        assert_eq!(v.warnings.len(), 1);
        assert_eq!(v.warnings[0].location.as_deref(), Some("ABCDEF+Symbol"));
    }

    #[test]
    fn test_conversion_config_builder() {
        let config = ConversionConfig::new()
            .embed_fonts(false)
            .remove_javascript(false)
            .flatten_transparency(false);

        assert!(!config.embed_fonts);
        assert!(!config.remove_javascript);
        assert!(!config.flatten_transparency);
    }

    #[test]
    fn test_converter_creation() {
        let converter = PdfAConverter::new(PdfALevel::A2b);
        assert_eq!(converter.level(), PdfALevel::A2b);
    }

    #[test]
    fn test_conversion_result() {
        let mut result = ConversionResult::new(PdfALevel::A2b);
        assert!(!result.success);
        assert_eq!(result.level, PdfALevel::A2b);
        assert!(result.actions.is_empty());
        assert!(result.errors.is_empty());

        result.add_action(ConversionAction::new(ActionType::AddedXmpMetadata, "Test action"));
        assert_eq!(result.actions.len(), 1);

        result.add_error(ConversionError::new(ErrorCode::FontNotEmbedded, "Test error"));
        assert_eq!(result.errors.len(), 1);
    }

    #[test]
    fn test_xmp_generation() {
        let converter = PdfAConverter::new(PdfALevel::A2b);
        let xmp = converter.generate_xmp_metadata();

        assert!(xmp.contains("<pdfaid:part>2</pdfaid:part>"));
        assert!(xmp.contains("<pdfaid:conformance>B</pdfaid:conformance>"));
    }

    #[test]
    fn test_action_type() {
        let action = ConversionAction::new(ActionType::AddedXmpMetadata, "Added metadata")
            .with_fixed_error(ErrorCode::MissingXmpMetadata);

        assert_eq!(action.action_type, ActionType::AddedXmpMetadata);
        assert_eq!(action.fixed_error, Some(ErrorCode::MissingXmpMetadata));
    }

    #[test]
    fn test_conversion_config_remove_encryption() {
        let config = ConversionConfig::default();
        assert!(config.remove_encryption);
        assert!(config.remove_embedded_files);
        assert!(!config.add_structure);
        assert!(config.icc_profile.is_none());
    }

    #[test]
    fn test_conversion_config_add_structure() {
        let config = ConversionConfig::new().add_structure(true);
        assert!(config.add_structure);
    }

    #[test]
    fn test_conversion_config_with_icc_profile() {
        let profile = vec![1, 2, 3, 4];
        let config = ConversionConfig::new().with_icc_profile(profile.clone());
        assert_eq!(config.icc_profile.unwrap(), profile);
    }

    #[test]
    fn test_converter_with_config() {
        let config = ConversionConfig::new().embed_fonts(false);
        let converter = PdfAConverter::new(PdfALevel::A1b).with_config(config);
        assert_eq!(converter.level(), PdfALevel::A1b);
    }

    #[test]
    fn test_converter_levels() {
        for level in [
            PdfALevel::A1a,
            PdfALevel::A1b,
            PdfALevel::A2a,
            PdfALevel::A2b,
            PdfALevel::A2u,
            PdfALevel::A3a,
            PdfALevel::A3b,
            PdfALevel::A3u,
        ] {
            let converter = PdfAConverter::new(level);
            assert_eq!(converter.level(), level);
        }
    }

    #[test]
    fn test_xmp_generation_a1b() {
        let converter = PdfAConverter::new(PdfALevel::A1b);
        let xmp = converter.generate_xmp_metadata();
        assert!(xmp.contains("<pdfaid:part>1</pdfaid:part>"));
        assert!(xmp.contains("<pdfaid:conformance>B</pdfaid:conformance>"));
        assert!(xmp.contains("xmpmeta"));
        assert!(xmp.contains("xpacket"));
    }

    #[test]
    fn test_xmp_generation_a3a() {
        let converter = PdfAConverter::new(PdfALevel::A3a);
        let xmp = converter.generate_xmp_metadata();
        assert!(xmp.contains("<pdfaid:part>3</pdfaid:part>"));
        assert!(xmp.contains("<pdfaid:conformance>A</pdfaid:conformance>"));
    }

    #[test]
    fn test_xmp_generation_a2u() {
        let converter = PdfAConverter::new(PdfALevel::A2u);
        let xmp = converter.generate_xmp_metadata();
        assert!(xmp.contains("<pdfaid:part>2</pdfaid:part>"));
        assert!(xmp.contains("<pdfaid:conformance>U</pdfaid:conformance>"));
    }

    #[test]
    fn test_conversion_result_new() {
        let result = ConversionResult::new(PdfALevel::A2b);
        assert!(!result.success);
        assert_eq!(result.level, PdfALevel::A2b);
        assert!(result.actions.is_empty());
        assert!(result.errors.is_empty());
    }

    #[test]
    fn test_conversion_result_add_action() {
        let mut result = ConversionResult::new(PdfALevel::A1b);
        result.add_action(ConversionAction::new(ActionType::RemovedJavaScript, "Removed JS"));
        result
            .add_action(ConversionAction::new(ActionType::RemovedEncryption, "Removed encryption"));
        assert_eq!(result.actions.len(), 2);
    }

    #[test]
    fn test_conversion_result_add_error() {
        let mut result = ConversionResult::new(PdfALevel::A1b);
        result.add_error(ConversionError::new(ErrorCode::FontNotEmbedded, "Cannot embed font"));
        assert_eq!(result.errors.len(), 1);
        assert_eq!(result.errors[0].error_code, ErrorCode::FontNotEmbedded);
        assert_eq!(result.errors[0].reason, "Cannot embed font");
    }

    #[test]
    fn test_conversion_action_debug_clone() {
        let action = ConversionAction::new(ActionType::AddedLanguage, "Added en");
        let cloned = action.clone();
        assert_eq!(cloned.action_type, ActionType::AddedLanguage);
        let debug = format!("{:?}", action);
        assert!(debug.contains("AddedLanguage"));
    }

    #[test]
    fn test_conversion_error_debug_clone() {
        let error = ConversionError::new(ErrorCode::EncryptionNotAllowed, "Encrypted");
        let cloned = error.clone();
        assert_eq!(cloned.error_code, ErrorCode::EncryptionNotAllowed);
        let debug = format!("{:?}", error);
        assert!(debug.contains("EncryptionNotAllowed"));
    }

    #[test]
    fn test_all_action_types() {
        let types = vec![
            ActionType::AddedXmpMetadata,
            ActionType::AddedPdfaIdentification,
            ActionType::EmbeddedFont,
            ActionType::AddedOutputIntent,
            ActionType::RemovedJavaScript,
            ActionType::RemovedEncryption,
            ActionType::FlattenedTransparency,
            ActionType::RemovedEmbeddedFiles,
            ActionType::AddedStructure,
            ActionType::FixedAnnotation,
            ActionType::AddedLanguage,
        ];
        for t in types {
            let copy = t;
            assert_eq!(t, copy);
            let debug = format!("{:?}", t);
            assert!(!debug.is_empty());
        }
    }

    #[test]
    fn test_converter_debug_clone() {
        let converter = PdfAConverter::new(PdfALevel::A2b);
        let cloned = converter.clone();
        assert_eq!(cloned.level(), PdfALevel::A2b);
        let debug = format!("{:?}", converter);
        assert!(debug.contains("PdfAConverter"));
    }

    #[test]
    fn test_srgb_icc_profile() {
        let profile = PdfAConverter::get_srgb_icc_profile();
        assert!(!profile.is_empty());
    }

    #[test]
    fn test_conversion_config_debug_clone() {
        let config = ConversionConfig::new().embed_fonts(false);
        let cloned = config.clone();
        assert!(!cloned.embed_fonts);
        let debug = format!("{:?}", config);
        assert!(debug.contains("ConversionConfig"));
    }

    #[test]
    fn test_conversion_result_debug_clone() {
        let result = ConversionResult::new(PdfALevel::A1a);
        let cloned = result.clone();
        assert_eq!(cloned.level, PdfALevel::A1a);
        let debug = format!("{:?}", result);
        assert!(debug.contains("ConversionResult"));
    }
}
