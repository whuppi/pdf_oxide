//! Proofs of the engine behaviour no Dart battery can observe.
//!
//! Every test here opens a document or an editor, and its doc comment says
//! why a battery in `test/ops/` cannot see what it proves. A proof a battery
//! can make belongs there.

#[cfg(feature = "rendering")]
mod band_proof;
mod bimodal_line_starts;
#[cfg(feature = "rendering")]
mod cancel_at_every_poll;
mod alone;
mod builder_page_fonts;
mod cancel_job;
mod cancel_polls;
mod cmap_bytes;
mod content_inline;
mod content_stream;
mod deep_page_tree;
mod depth_limits;
#[cfg(feature = "signatures")]
mod signature_attacks;
mod fuzz_finds;
mod packed_limits;
mod image_limits;
#[cfg(feature = "office")]
mod object_end;
mod object_header;
mod office_depth;
#[cfg(feature = "rendering")]
mod render_limits;
mod determinism;
mod encrypted_object_streams;
mod encrypted_streams;
mod executor_state;
mod text_string_codec;
mod name_bytes;
#[cfg(feature = "native-bridge")]
mod executor_isolation;
mod heap_counts;
mod shared_state;
#[cfg(all(feature = "native-bridge", feature = "rendering"))]
mod machine_font_caches;
#[cfg(feature = "extract")]
mod markup_as_text;
#[cfg(feature = "native-bridge")]
mod executor_boundary;
#[cfg(feature = "native-bridge")]
mod edit_cost;
#[cfg(feature = "native-bridge")]
mod failed_jobs;
mod document_pages;
mod editor_deflate;
mod editor_encrypted_compress;
mod editor_duplicates;
mod editor_merge;
mod editor_nested;
mod editor_objstm;
mod editor_orphans;
mod editor_packed;
mod editor_page_sets;
mod dingbats_once;
mod flatten_reading;
mod flatten_scaling;
mod editor_trailer;
mod incremental_wall;
#[cfg(feature = "rendering")]
mod ext_gstate_lines;
#[cfg(feature = "rendering")]
mod unembedded_faces;
#[cfg(feature = "rendering")]
mod caller_faces;
mod core_faces;
#[cfg(feature = "rendering")]
mod cjk_cid_render;
mod merged_flatten;
mod removed_fields;
#[cfg(feature = "pdfa")]
mod pdfa_shown_fonts;
mod filter_readers;
#[cfg(all(feature = "rendering", feature = "pdfa"))]
mod builder_fonts;
mod builder_text_marks;
mod font_env;
mod form_images;
#[cfg(feature = "rendering")]
mod extract_1bit;
#[cfg(feature = "rendering")]
mod extract_jbig2_gray;
#[cfg(feature = "rendering")]
mod jbig2_rows;
#[cfg(feature = "rendering")]
mod image_placement;
mod jpeg_hostile;
#[cfg(feature = "rendering")]
mod jpeg_rows;
#[cfg(feature = "rendering")]
mod extract_jpeg_window;
#[cfg(feature = "rendering")]
mod extract_proof;
#[cfg(feature = "rendering")]
mod fax_proof;
#[cfg(feature = "rendering")]
mod font_subset;
#[cfg(feature = "rendering")]
mod font_subset_walk;
#[cfg(feature = "rendering")]
mod group_proof;
#[cfg(feature = "rendering")]
mod reduce_proof;
#[cfg(feature = "rendering")]
mod render_named_glyphs;
mod editor_page_resources;
mod editor_pages;
mod editor_resource_prune;
mod builder_image_stream;
mod editor_save;
mod kept_encryption;
mod legacy_decoders;
mod load_lock;
mod lzw;
mod mem_bounded_tables;
mod mem_caps;
mod mem_cmap;
mod mem_declared;
mod mem_encrypted_duplicates;
mod mem_fixture;
mod mem_fonts;
mod mem_incremental;
mod mem_page_text;
#[cfg(feature = "pdfa")]
mod mem_pdfa_xmp;
mod mem_structure;
mod mem_xfa;
mod mem_xmp;
mod source_failure;
mod span_dedupe_same;
mod assembly_state;
mod filter_in_place;
mod glyph_stream;
mod row_snapping_state;
mod sort_in_place;
mod sort_sites_same;
mod span_merge_same;
mod own_process;
mod page_operators;
#[cfg(feature = "rendering")]
mod pattern_paint;
#[cfg(feature = "pdfa")]
mod pdfa_appearances;
#[cfg(feature = "pdfa")]
mod pdfa_caller_face;
#[cfg(all(feature = "pdfa", feature = "rendering"))]
mod pdfa_one_walk;
#[cfg(all(feature = "pdfa", feature = "rendering"))]
mod pdfa_fonts_by_name;
mod page_tree_inherited;
mod page_tree_reads;
#[cfg(feature = "pdfa")]
mod pdfa_appearance_fonts;
#[cfg(feature = "pdfa")]
mod pdfa_cff_widths;
#[cfg(feature = "pdfa")]
mod pdfa_claim;
#[cfg(feature = "pdfa")]
mod pdfa_output_intent_profile;
#[cfg(feature = "rendering")]
mod predictor_depths;
#[cfg(feature = "rendering")]
mod image_mods_belt;
#[cfg(feature = "rendering")]
mod redact_after_value;
#[cfg(feature = "rendering")]
mod redact_all_or_nothing;
mod redact_pass;
#[cfg(feature = "rendering")]
mod redact_flatten;
#[cfg(feature = "rendering")]
mod redact_font_scrub;
#[cfg(feature = "rendering")]
mod redact_gaps;
#[cfg(feature = "rendering")]
mod redact_path_ink;
mod redact_paths;
#[cfg(not(feature = "rendering"))]
mod redact_refusal;
#[cfg(feature = "rendering")]
mod redact_copies;
#[cfg(feature = "rendering")]
mod redact_image_save;
#[cfg(feature = "rendering")]
mod redact_jpeg_dct;
#[cfg(feature = "rendering")]
mod redact_path_save;
#[cfg(feature = "rendering")]
mod redact_random;
#[cfg(feature = "rendering")]
mod redact_save;
#[cfg(feature = "rendering")]
mod redact_beside_content;
#[cfg(feature = "rendering")]
mod redact_glyph_names;
#[cfg(feature = "rendering")]
mod redact_judged;
#[cfg(feature = "rendering")]
mod redact_leftovers;
#[cfg(feature = "rendering")]
mod sanitize_places;
#[cfg(feature = "rendering")]
mod redact_line_boxes;
#[cfg(feature = "rendering")]
mod redact_overhang;
#[cfg(feature = "rendering")]
mod redact_shared_content;
#[cfg(feature = "rendering")]
mod redact_staged;
#[cfg(feature = "rendering")]
mod redact_type1;
#[cfg(feature = "rendering")]
mod redact_text_random;
#[cfg(feature = "rendering")]
mod redact_text_state;
#[cfg(feature = "rendering")]
mod render_fit_crop;
#[cfg(feature = "rendering")]
mod render_gaps;
#[cfg(feature = "rendering")]
mod render_region_crop;
#[cfg(feature = "rendering")]
mod render_resampling;
#[cfg(feature = "rendering")]
mod render_stream;
#[cfg(feature = "rendering")]
mod render_text_advance;
mod scan_proof;
mod row_snapping_same;
#[cfg(feature = "extract")]
mod search_hits;
#[cfg(feature = "rendering")]
mod stencil_proof;
#[cfg(feature = "rendering")]
mod source_trips;
mod stream_extent;
mod stream_head;
mod support;
mod table_rulings;
mod text_dense_baseline;
#[cfg(feature = "extract")]
mod text_known_widths;
#[cfg(feature = "rendering")]
mod text_render_modes;
mod text_search_agree;
#[cfg(feature = "rendering")]
mod text_standard_widths;
mod text_state_font;
#[cfg(feature = "rendering")]
mod text_symbol_codes;
mod text_tj_chunks;
#[cfg(feature = "rendering")]
mod watermark_positions;
#[cfg(feature = "rendering")]
mod per_call;
#[cfg(feature = "rendering")]
mod watermark_layers;
mod sort_cancel;
mod attachment_stream;
mod editor_streamed_inputs;
mod held_sources;
#[cfg(all(feature = "signatures", feature = "tsa-client"))]
mod tsa_reply_cap;
#[cfg(feature = "rendering")]
mod redact_extra_type3;
#[cfg(feature = "rendering")]
mod editor_choice_values;
#[cfg(feature = "rendering")]
mod editor_content_sets;
#[cfg(feature = "rendering")]
mod editor_field_removals;
#[cfg(feature = "rendering")]
mod form_audit_findings;
#[cfg(feature = "rendering")]
mod widget_text;
mod standard_font_metrics;
#[cfg(feature = "extract")]
mod winansi_marks;
mod xml_stray;
#[cfg(feature = "rendering")]
mod zapf_dingbats;
#[cfg(feature = "rendering")]
mod editor_redact_overlay;
mod word_offsets;
#[cfg(feature = "extract")]
mod rotated_lines;
#[cfg(all(feature = "rendering", feature = "pdfa"))]
mod pdfa_widths_kept;
#[cfg(all(feature = "rendering", feature = "office"))]
mod office_run_faces;
#[cfg(feature = "rendering")]
mod appearance_clip;
mod inherited_resources;
mod stamp_opacity;
#[cfg(feature = "rendering")]
mod odd_dash;
#[cfg(feature = "rendering")]
mod group_composite;
#[cfg(feature = "rendering")]
mod type3_advance;
#[cfg(all(feature = "rendering", feature = "pdfa"))]
mod subset_reach;
#[cfg(feature = "rendering")]
mod soft_mask_matrix;
#[cfg(feature = "rendering")]
mod type3_state;
#[cfg(all(feature = "rendering", feature = "pdfa"))]
mod text_scaling;
mod font_reparse;
mod form_images_reread;
#[cfg(feature = "rendering")]
mod caller_face_reads;
mod new_numbers;
mod unread_rows;
mod stream_comment;
mod unparsed_object;
mod unreadable_page;
#[cfg(feature = "rendering")]
mod borrowed_map;
#[cfg(feature = "rendering")]
mod font_identity;
mod root_count;
