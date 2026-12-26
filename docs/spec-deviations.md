# Deliberate departures from ISO 32000-1

pdf_oxide follows ISO 32000-1:2008 (`docs/spec/pdf.md`). In the few places listed here it knowingly does something other than the literal text of the standard. Each entry gives:
- the clause and what it says;
- what the library does instead, and why;
- the option that changes it, if any;
- the code and the tests that pin the behaviour.

`tests/test_spec_deviations_point_at_real_code.rs` checks that every file and test named here exists. So when the code moves, this document has to move with it.

Add an entry whenever a new departure is confirmed. Each entry must point at code and a test.

---

## 1. DeviceCMYK to RGB

- **Clause:** §10.3.5 (informative). It gives the conversion `red = 1.0 − min(1.0, cyan + black)`, and likewise for green and blue.
- **What the library does:** `cmyk_to_rgb` in `src/color/mod.rs` interpolates between the measured colours of the process inks (the corners of the CMYK cube). So 100 % K is the ink's near-black `#231F20`, not `#000000`, and 100 % cyan is the cyan ink, not `#00FFFF`. This applies to fills, strokes, text, shadings and images whenever no colour management module is in use.
- **Why:** the formula treats the inks as ideal subtractive primaries. Rendered against a swatch set, it misses printed colour by a wide margin, while the process-ink model is within 1/255 across the gamut. MuPDF, pdfium and poppler also use ink-based conversions rather than the formula.
- **Option:** none. There is no switch to the formula.
- **Tests:**
  - `test_full_cyan_is_the_process_ink_in_a_fill_and_an_image` and `test_full_black_is_the_process_ink_in_a_fill_and_an_image` (`tests/test_device_cmyk_is_one_process_ink_model_everywhere.rs`);
  - `test_cmyk_black_is_the_measured_ink_corner_not_rgb_zero` (`tests/test_cmyk_forward_and_inverse_move_together.rs`).

## 2. A luminosity soft mask whose group paints nothing

- **Clause:** §11.6.5.2. The mask's group is composited over its `/BC` backdrop, black by default, so a group that paints nothing yields a mask of zero and hides the masked content entirely.
- **What the library does:** the renderer discards such a mask and reports that it did, so the content is drawn unmasked (`src/rendering/page_renderer.rs`).
- **Why:** a mask that hides everything is a producer's mistake far more often than an intent, and MuPDF, pdfium, poppler and Ghostscript discard it the same way. The report makes the decision visible.
- **Option:** `RenderOptions::strict_soft_masks = true` applies the mask literally. Either way, a discarded mask is reported.
- **Tests:** `test_an_empty_group_is_discarded_and_reported`, `test_strict_rendering_applies_the_empty_mask` and `test_a_black_group_masks_and_is_not_reported` (`tests/test_empty_luminosity_mask_is_reported.rs`).

## 3. A free cross-reference entry whose object is still in the file

- **Clauses:** §7.5.4: a free entry gives the generation the object number takes next. §7.3.10: a reference to an object that is not defined is the null object.
- **What the library does:**
<!-- ── pdf_manipulator patch: one object number answers with one object ── -->
  - A free entry is null, whatever the file still holds of its object, with one exception, in a table whose entries are 21 bytes (a space before a CR and LF) where §7.5.4 has 20. There the entry is read as in use when all three hold: the file has one revision (one cross-reference section, no `/Prev`, no `/XRefStm`); the entry's first field is the exact offset of that same object's `N G obj` header; and the generation in the header is the entry's own. `in_use_by_its_own_header` (`src/document.rs`) decides this once, when the file opens.
  - In a file whose table cannot be read and is rebuilt, the table says nothing, and objects are found by a scan of the file and of its object streams.
- **Why:** PDFium, qpdf and Poppler reject a table of 21-byte entries and read the objects from the file, and they believe one of 20-byte entries. A true free entry holds the next free object's number and the generation its own number takes next, so one that holds its object's own place and generation was written for an object in use, and only the flag is damaged. Nothing else in a free entry says that the object should be read, and reading it back would return content that its author deleted, and write it into every save.
<!-- ── end pdf_manipulator patch ── -->
- **Option:** none.
- **Tests:**
<!-- ── pdf_manipulator patch: one object number answers with one object ── -->
  - `test_a_free_entry_with_no_place_is_null_though_its_body_is_present` (`tests/test_a_free_entry_with_its_body_still_present_is_recovered.rs`);
  - `a_long_entry_marked_free_at_its_own_header_is_in_use`, `a_free_entry_that_is_not_its_own_objects_is_null` and `an_object_an_update_deleted_reaches_no_output` (`tests/test_one_number_loads_one_object.rs`);
<!-- ── end pdf_manipulator patch ── -->
  - `test_an_object_freed_for_good_is_null` and `test_an_object_freed_to_a_later_generation_is_null` (`tests/test_freed_object_is_null.rs`).
