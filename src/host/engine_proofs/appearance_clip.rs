//! An annotation's appearance is a form XObject, and a form's `/BBox` clips
//! what it paints (ISO 32000-1 §12.5.5 and §8.10.1): the render of the
//! annotation and of the page it was flattened into are the same pixels.

#![cfg(feature = "rendering")]

use crate::host::dispatch::{edit_add_stamp, edit_flatten_annotations};
use crate::host::engine_state::EngineState;

use super::support::{obj, open_editor_from_bytes, render_of, stream_object, write_pdf};

/// A 300 by 300 page holding one square annotation over `/Rect` whose
/// appearance, of `bbox`, is `content`.
fn annotated(rect: &str, bbox: &str, content: &str) -> Vec<u8> {
    write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Annots [4 0 R] >>"),
        obj(4, &format!("<< /Type /Annot /Subtype /Square /Rect {rect} /AP << /N 5 0 R >> >>")),
        (5, stream_object(5, &format!("/Type /XObject /Subtype /Form /BBox {bbox}"), content.as_bytes())),
    ])
}

fn flattened(pdf: &[u8]) -> Vec<u8> {
    let mut editor = open_editor_from_bytes(pdf, "appearance_clip");
    edit_flatten_annotations(&mut editor, None).unwrap();
    editor.save_to_bytes().unwrap()
}

/// The pixel at user space (`x`, `y`), whose row counts from the bottom.
fn at(image: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = image.get_pixel(x, 299 - y).0;
    [p[0], p[1], p[2]]
}

/// No battery reads which pixels a render paints outside an annotation.
#[test]
fn an_appearance_is_clipped_to_its_box_as_the_flattened_form_is() {
    let pdf = annotated("[100 100 200 200]", "[0 0 100 100]", "1 0 0 rg -20 -20 140 140 re f");
    let (shown, flat) = (render_of(&pdf), render_of(&flattened(&pdf)));
    assert_eq!(at(&shown, 150, 150), [255, 0, 0]);
    for (x, y) in [(90, 150), (210, 150), (150, 90), (150, 210)] {
        assert_eq!(at(&shown, x, y), [255, 255, 255], "outside the box at {x},{y}");
    }
    assert_eq!(shown, flat, "the flattened page renders the same");
}

/// A border stroked on the box's edge, as widgets draw theirs, keeps its
/// inner half: the half inside the box is as dark as the line's own coverage
/// makes it, not paled a second time by the clip, and the half outside is gone.
#[test]
fn a_border_on_the_box_edge_is_not_paled_by_the_clip() {
    let pdf = annotated("[100 100 200 200]", "[0 0 100 100]", "1 w 0 G 0 0 100 100 re S");
    let (shown, flat) = (render_of(&pdf), render_of(&flattened(&pdf)));
    let [inside, ..] = at(&shown, 100, 150);
    assert!((126..=129).contains(&inside), "half the line's ink inside the box: {inside}");
    assert_eq!(at(&shown, 99, 150), [255, 255, 255], "nothing outside the box");
    assert_eq!(shown, flat);
}

/// The stamp's ink: the pixels that are not the white page.
fn ink(image: &image::RgbaImage) -> Vec<(u32, u32)> {
    image.enumerate_pixels().filter(|(.., p)| p.0 != [255, 255, 255, 255]).map(|(x, y, _)| (x, 299 - y)).collect()
}

/// A stamp's border and label stay inside its bounds, the border whole, and
/// the flattened page shows the same pixels.
#[test]
fn a_stamp_renders_whole_inside_its_bounds_flattened_or_not() {
    let _lane = EngineState::new();
    let page = write_pdf(&[
        obj(1, "<< /Type /Catalog /Pages 2 0 R >>"),
        obj(2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
        obj(3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>"),
    ]);
    for label in ["Draft", "Experimental", "NotForPublicRelease"] {
        let mut editor = open_editor_from_bytes(&page, "appearance_clip_stamp");
        edit_add_stamp(&mut editor, &[0], label, 100.0, 100.0, 100.0, 40.0, 1.0).unwrap();
        let stamped = editor.save_to_bytes().unwrap();
        let (shown, flat) = (render_of(&stamped), render_of(&flattened(&stamped)));
        assert_eq!(shown, flat, "{label}");
        let ink = ink(&shown);
        assert!(ink.iter().all(|&(x, y)| (100..200).contains(&x) && (100..140).contains(&y)), "{label}");
        for x in [100, 101, 198, 199] {
            assert_eq!(at(&shown, x, 120), [255, 0, 0], "{label}: the border's side at {x}");
        }
        for y in [100, 101, 138, 139] {
            assert_eq!(at(&shown, 150, y), [255, 0, 0], "{label}: the border's edge at {y}");
        }
        // Between the border and the label, the page shows: nothing is cut off.
        // Away from the rounded corners, whose radius is 5.
        for y in 107..133 {
            assert_eq!(at(&shown, 102, y), [255, 255, 255], "{label}: the label reaches the border at {y}");
            assert_eq!(at(&shown, 197, y), [255, 255, 255], "{label}: the label reaches the border at {y}");
        }
    }
}
