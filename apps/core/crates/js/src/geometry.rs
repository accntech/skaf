//! Conversion between PDF default user space and Acrobat's widget rectangle convention.
/// Each output coordinate takes one PDF coordinate relative to one crop-box edge.
/// Right and top edges reverse direction. The inverse uses the same mapping.
fn axes(rotation: i64) -> [(usize, usize); 4] {
    match rotation.rem_euclid(360) {
        90 => [(1, 1), (0, 2), (3, 1), (2, 2)],
        180 => [(2, 2), (1, 3), (0, 2), (3, 3)],
        270 => [(3, 3), (2, 0), (1, 3), (0, 0)],
        _ => [(0, 0), (3, 1), (2, 0), (1, 1)],
    }
}

pub fn rotate_rect(rect: [f64; 4], crop: [f64; 4], rotation: i64) -> [f64; 4] {
    axes(rotation).map(|(component, edge)| if edge < 2 { rect[component] - crop[edge] } else { crop[edge] - rect[component] })
}

pub fn unrotate_rect(rect: [f64; 4], crop: [f64; 4], rotation: i64) -> [f64; 4] {
    let mut pdf = [0.0; 4];
    for ((component, edge), value) in axes(rotation).into_iter().zip(rect) {
        pdf[component] = if edge < 2 { crop[edge] + value } else { crop[edge] - value };
    }
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    /// All quarter-turn rotations round-trip rectangle coordinates with a nonzero crop origin.
    fn rotated_widget_rectangles_roundtrip_with_shifted_crop_boxes() {
        let rect = [30.0, 50.0, 90.0, 100.0];
        let crop = [20.0, 40.0, 620.0, 840.0];
        for rotation in [0, 90, 180, 270] {
            assert_eq!(unrotate_rect(rotate_rect(rect, crop, rotation), crop, rotation), rect);
        }
    }
}
