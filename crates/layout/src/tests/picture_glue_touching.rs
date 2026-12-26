use super::picture_glue::lines;

fn pair(gap: bool, width: f32) -> Vec<String> {
    let label = if gap { "  Glued" } else { " Glued" };
    let first = 150.;
    let second = 1 + usize::from(gap);
    lines(label, &[(0, first, 20.), (1, 20., 20.), (second, 20., 20.)], Some(width))
}

#[test]
fn attached_images_follow_text_across_the_wrap_boundary() {
    assert_eq!(pair(false, 200.), ["O_", "OOTTTTT"]);
    assert_eq!(pair(false, 400.), ["O_OOTTTTT"]);
}

#[test]
fn whitespace_makes_images_independently_wrappable() {
    assert_eq!(pair(true, 200.), ["O_O_", "OTTTTT"]);
    assert_eq!(pair(true, 400.), ["O_O_OTTTTT"]);
}
