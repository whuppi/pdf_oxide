//! A soft mask is placed by the matrix in force at the `gs` that sets it, on
//! top of the mask group's own `/Matrix` (ISO 32000-1 §11.6.5.2).

#![cfg(feature = "rendering")]

use super::support::{colour_at, page_with, render_of, stream_object};
use crate::rendering::mask_group_renders;

/// A page setting a luminosity mask whose group fills `0 0 20 20` white, then
/// painting with `content`. The group's `/Matrix` is `matrix`.
fn page(content: &str, matrix: &str) -> Vec<u8> {
    page_with(
        content,
        "/ExtGState << /M << /SMask << /S /Luminosity /G 5 0 R >> >> >>",
        &[stream_object(
            5,
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix {matrix} /Group << /S /Transparency /CS /DeviceGray >>"),
            b"1 g 0 0 20 20 re f",
        )],
    )
}

fn dark(img: &image::RgbaImage, x: u32, y: u32) -> bool {
    colour_at(img, x, y)[0] < 128
}

/// The mask moves with the `cm`: black only where the group's square lands.
#[test]
fn the_mask_takes_the_matrix_at_the_gs() {
    let img = render_of(&page("q 1 0 0 1 50 50 cm /M gs 0 0 40 40 re f Q", "[1 0 0 1 0 0]"));
    assert!(dark(&img, 60, 60), "inside the moved square");
    assert!(!dark(&img, 80, 80), "outside it");
    assert!(!dark(&img, 10, 10), "the page origin");
}

/// A producer's flipped page with the group's `/Matrix` its inverse.
#[test]
fn the_group_matrix_stacks_on_the_matrix_at_the_gs() {
    let img = render_of(&page(
        "q 2 0 0 -2 0 100 cm /M gs 0 0 50 50 re f Q",
        "[0.5 0 0 -0.5 0 50]",
    ));
    // The group's square lands at page 0..20.
    assert!(dark(&img, 10, 10), "inside");
    assert!(!dark(&img, 30, 30), "outside");
    assert!(!dark(&img, 10, 40), "above");
}

/// Every paint under one mask reads the group once.
#[test]
fn a_mask_group_is_drawn_once_for_the_paints_under_it() {
    let fills = "0 0 1 1 re f ".repeat(100);
    let before = mask_group_renders();
    render_of(&page(&format!("/M gs {fills}"), "[1 0 0 1 0 0]"));
    assert_eq!(mask_group_renders() - before, 1);
}
