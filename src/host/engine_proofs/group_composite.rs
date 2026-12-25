//! A transparency group's result is painted into its parent with the opacity
//! and blend mode in force at its `Do` (ISO 32000-1 §11.4.5: the objects in the
//! group have opacity 1, the group as a whole the parent's).

#![cfg(feature = "rendering")]

use super::support::{colour_at, page_with, render_of, stream_object};

/// A blue page, then the form `/F` painted under the graphics state `/G`.
fn painted(state: &str, group: &str, inside: &str) -> [u8; 3] {
    let pdf = page_with(
        "0 0 1 rg 0 0 100 100 re f /G gs /F Do",
        &format!("/ExtGState << /G << {state} >> >> /XObject << /F 5 0 R >>"),
        &[stream_object(
            5,
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency {group} >>"),
            inside.as_bytes(),
        )],
    );
    colour_at(&render_of(&pdf), 50, 50)
}

fn near(got: [u8; 3], want: [u8; 3], what: &str) {
    for i in 0..3 {
        assert!((got[i] as i32 - want[i] as i32).abs() <= 1, "{what}: {got:?}, expected {want:?}");
    }
}

const RED: &str = "1 0 0 rg 10 10 80 80 re f";

/// Red at half opacity over blue is `(128, 0, 127)`.
#[test]
fn a_group_takes_the_opacity_at_its_do() {
    near(painted("/ca 0.5", "/I true", RED), [128, 0, 127], "isolated");
    near(painted("/ca 0.5", "", RED), [128, 0, 127], "not isolated");
    near(painted("/ca 0", "/I true", RED), [0, 0, 255], "clear");
}

/// The group is painted over the page, not blended with it, when the state has
/// no blend mode of its own.
#[test]
fn a_group_takes_the_blend_mode_at_its_do() {
    let grey = "0.5 0.5 0.5 rg 10 10 80 80 re f";
    near(painted("/BM /Multiply", "/I true", grey), [0, 0, 128], "isolated");
    near(painted("/BM /Multiply", "", grey), [0, 0, 128], "not isolated");
    // Multiply then half: half way from blue (0,0,255) to (0,0,128).
    near(painted("/BM /Multiply /ca 0.5", "/I true", grey), [0, 0, 191], "both");
}
