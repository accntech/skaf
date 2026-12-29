use super::*;

#[test]
fn clipped_text_runs_keep_file_offsets_and_stop_at_the_first_refusal() {
    let data = [0x80, 0, 0x41, 0, 0x42, 0];
    let mut run = TextRun { data: &data, file_base: 90, wide: true, attrs: PieceAttrs::default() };
    let mut seen = Vec::new();
    assert!(
        !run.read(23, 1, 2, &mut |cp, offset, value, _| {
            seen.push((cp, offset, value));
            Ok(false)
        })
        .unwrap()
    );
    assert_eq!(seen, [(23, 92, 65)]);
    assert!(run.read(0, usize::MAX, 1, &mut |_, _, _, _| panic!("Invalid range should fail before reading")).is_err());
    assert!(run.read(0, 2, 2, &mut |_, _, _, _| panic!("Invalid range should fail before reading")).is_err());
    run.wide = false;
    for (page, expected) in [(None, 0x20ac), (Some(1251), 0x80)] {
        run.attrs.page = page;
        assert!(
            run.read(13, 0, 1, &mut |cp, offset, value, attrs| {
                assert_eq!((cp, offset, value, attrs.page), (13, 90, expected, page));
                Ok(true)
            })
            .unwrap()
        );
    }
}

#[test]
fn trailing_styles_cannot_consume_another_table_record() {
    let mut file = Source { word: vec![0; FIB_MAX], table: vec![0; 128], count: 5, lengths: [0; 7], core: Default::default(), contiguous: None };
    let style = FIB_DIRECTORY + 8;
    let following = FIB_DIRECTORY + 16;
    file.word[style..style + 4].copy_from_slice(&16u32.to_le_bytes());
    file.word[style + 4..style + 8].copy_from_slice(&48u32.to_le_bytes());
    file.word[following..following + 4].copy_from_slice(&80u32.to_le_bytes());
    file.word[following + 4..following + 8].copy_from_slice(&12u32.to_le_bytes());
    assert_eq!(file.record_tail(1, 512).unwrap().len(), 64);
    assert_eq!(file.record_tail(1, 3).unwrap().len(), 51);

    // An earlier record extending across the declared end owns this gap.
    file.word[following..following + 4].copy_from_slice(&12u32.to_le_bytes());
    file.word[following + 4..following + 8].copy_from_slice(&60u32.to_le_bytes());
    assert!(file.record_tail(1, 512).is_none());
}
