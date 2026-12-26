//! A dash array of an odd count of lengths is used cyclically (ISO 32000-1
//! §8.4.3.6), so `[10] 0` is ten on and ten off.

#![cfg(feature = "rendering")]

use super::support::{colour_at, page_with, render_of};

fn drawn(dash: &str) -> Vec<bool> {
    let pdf = page_with(&format!("{dash} d 4 w 0 50 m 100 50 l S"), "", &[]);
    let img = render_of(&pdf);
    [5, 15, 25, 35].iter().map(|&x| colour_at(&img, x, 50)[0] < 128).collect()
}

/// No battery reads which pieces of a dashed line are painted.
#[test]
fn an_odd_dash_array_alternates_on_and_off() {
    assert_eq!(drawn("[10] 0"), [true, false, true, false]);
    // Three lengths: on 10, off 5, on 10, off 10, on 5, off 10.
    assert_eq!(drawn("[10 5 10] 0"), [true, true, false, true]);
}

/// An array of zeros dashes nothing away.
#[test]
fn a_dash_array_of_zeros_draws_a_solid_line() {
    assert_eq!(drawn("[0] 0"), [true, true, true, true]);
}
