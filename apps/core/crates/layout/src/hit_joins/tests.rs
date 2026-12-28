use super::*;

#[test]
fn sweep_agrees_with_exhaustive_geometry() {
    for size in [1, 9, 16, 31, 283] {
        let mut starts: Vec<_> = (0..size)
            .map(|i| {
                let top = (i * 17 % 43) as f32 - 21.;
                ((i * 7 % 37) as f32 - 18., top..top + (i * 11 % 29) as f32)
            })
            .collect();
        starts.push((-0., -6.0..4.0));
        starts.push((0., -2.0..10.0));
        let mut sweep = Sweep::new(starts.clone());
        for boundary in -24..48 {
            let bottom = boundary as f32;
            for column in -21..23 {
                let left = column as f32;
                let top = bottom - (column + 21) as f32 % 8.;
                let expected =
                    starts.iter().filter(|(x, span)| span.start < bottom && span.end > top && *x > left).map(|(x, _)| *x).min_by(f32::total_cmp);
                assert_eq!(sweep.boundary(left, top, bottom), expected);
            }
        }
    }
}

#[test]
fn nested_joins_at_one_position_need_only_one_activation() {
    let mut sweep = Sweep::new((0..8192).map(|i| (12.0, i as f32..9000.0)).collect());
    assert_eq!(sweep.events.len(), 1);
    assert_eq!(sweep.boundary(2., 54., 58.), Some(12.));
}

#[test]
fn coincident_rows_have_bounded_work() {
    let n = 8192;
    let mut sweep = Sweep::new((0..n).map(|i| (i as f32, 0.0..12.0)).collect());
    let visits = crate::work::count(|| {
        for i in 0..n {
            let expected = (i + 1 < n).then_some((i + 1) as f32);
            assert_eq!(sweep.boundary(i as f32, 0., 12.), expected);
        }
    });
    assert!(visits < 32 * n as u64, "{visits}");
}
