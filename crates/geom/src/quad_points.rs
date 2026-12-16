//! Decode independent eight-number records in the PDF QuadPoints entry.

/// Returns complete, finite records normalized to PDF single precision. A
/// malformed record consumes all eight entries before decoding the next one.
pub fn usable_quads<I: IntoIterator<Item = Option<f64>>>(entries: I) -> Vec<[f64; 8]> {
    let mut entries = entries.into_iter().fuse();
    std::iter::from_fn(move || {
        let mut raw = [None; 8];
        for cell in &mut raw {
            *cell = entries.next()?;
        }
        Some(raw)
    })
    .filter_map(|raw| {
        let quad = raw.map(|v| v.map_or(f32::NAN, |x| x as f32));
        quad.iter().all(|v| v.is_finite()).then(|| quad.map(f64::from))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::usable_quads;

    const A: [f64; 8] = [10.0, 20.0, 50.0, 20.0, 10.0, 40.0, 50.0, 40.0];
    const B: [f64; 8] = [60.0, 70.0, 90.0, 70.0, 60.0, 80.0, 90.0, 80.0];

    fn some(v: &[f64]) -> Vec<Option<f64>> {
        v.iter().copied().map(Some).collect()
    }

    #[test]
    fn finite_quads_are_all_usable() {
        assert_eq!(usable_quads(some(&[A, B].concat())), vec![A, B]);
        assert!(usable_quads(Vec::new()).is_empty());
    }

    #[test]
    fn an_all_nan_quad_is_unusable() {
        assert!(usable_quads(some(&[f64::NAN; 8])).is_empty());
    }

    #[test]
    fn one_non_finite_entry_makes_its_quad_unusable() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
            let mut q = A;
            q[3] = bad;
            assert_eq!(usable_quads(some(&[q, B].concat())), vec![B], "{bad}");
        }
    }

    #[test]
    fn usable_values_come_back_on_the_f32_grid() {
        let mut q = A;
        q[0] = 67_108_869.0; // `f32` cannot hold it exactly: it rounds to 67108872 there.
        q[1] = 0.1;
        let got = usable_quads(some(&q));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0][0], (67_108_869.0f64 as f32) as f64);
        assert_eq!(got[0][1], (0.1f64 as f32) as f64);
        assert_ne!(got[0][0], q[0]);
    }

    #[test]
    fn a_non_number_drops_its_quad_without_shifting_the_next() {
        let mut entries = some(&[A, B].concat());
        entries[2] = None;
        assert_eq!(usable_quads(entries), vec![B]);
    }

    #[test]
    fn a_trailing_partial_group_is_dropped() {
        assert_eq!(usable_quads(some(&[&A[..], &B[..4]].concat())), vec![A]);
    }
}
