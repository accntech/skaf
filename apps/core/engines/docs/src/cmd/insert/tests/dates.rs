use super::*;

#[test]
fn field_pictures_render_date_names_times_and_escaped_literals() {
    let cases = [
        ("MM/DD/YYYY", (17, 27, 3), "02/29/2024"),
        ("D MMMM YYYY", (17, 27, 3), "29 February 2024"),
        ("hh:mm", (17, 27, 3), "05:27"),
        ("h:mm", (17, 27, 3), "5:27"),
        ("HH:mm", (5, 7, 3), "05:07"),
        ("H' o''clock'", (8, 0, 0), "8 o'clock"),
        ("'Day' d 'at' h", (17, 0, 0), "Day 29 at 5"),
        ("yyyy 'and so", (0, 0, 0), "2024 and so"),
        ("yyyy '' MM", (0, 0, 0), "2024 ' 02"),
        ("d''MM", (0, 0, 0), "29'02"),
        ("yyyy a", (14, 30, 0), "2024 a"),
    ];
    for (picture, clock, expected) in cases {
        assert_eq!(format_date_parts(picture, 2024, 2, 29, clock, 0), expected, "{picture}");
    }
    let output = format_date("yyyy-MM-dd");
    assert_eq!(output.len(), 10);
    assert!(format_date("MMMM d, yyyy").contains(", "));
    let output = format_date("h:mm:ss am/pm");
    assert!(output.ends_with(" AM") || output.ends_with(" PM"));
    assert_eq!(output.bytes().filter(|&b| b == b':').count(), 2);
    for (field, value) in [(r#"DATE \@ "dddd, d MMMM" \* MERGEFORMAT"#, Some("dddd, d MMMM")), (r"TIME \@ HH:mm", Some("HH:mm")), ("DATE", None)] {
        assert_eq!(crate::cmd::references::date_picture(field).as_deref(), value);
    }
}

#[test]
fn date_period_tokens_lookup_case_insensitively_and_keep_quoted_text() {
    for token in ["A/P", "a/P", "A/p", "a/p", "am/pm"] {
        for (h, m, result) in [(19, 50, "7:50 PM"), (8, 4, "8:04 AM"), (12, 0, "12:00 PM"), (0, 0, "12:00 AM")] {
            assert_eq!(format_date_parts(&format!("h:mm {token}"), 2032, 12, 31, (h, m, 0), 0), result);
        }
    }
    for (text, expected) in [("h:mm 'A/P'", "7:50 A/P"), ("h:mm A/Px", "7:50 PMx"), ("A/P h:mm", "PM 7:50")] {
        assert_eq!(format_date_parts(text, 2032, 12, 31, (19, 50, 0), 0), expected);
    }
}

#[test]
fn time_offsets_shift_the_calendar_and_handle_extreme_timestamps() {
    const DAY: &str = "dddd d MMMM yyyy HH:mm";
    let show = |unix, off| {
        let (year, month, day, clock, weekday) = crate::cmd::local_civil(unix, off);
        let preview = format_date_parts(DAY, year, month as usize, day, clock, weekday);
        assert_eq!(preview, format_date_at(DAY, unix, off));
        preview
    };
    for (unix, zone, expected) in [
        (1_704_067_200, -3600, "Sunday 31 December 2023 23:00"),
        (1_704_067_200, 3600, "Monday 1 January 2024 01:00"),
        (1_704_067_200, 0, "Monday 1 January 2024 00:00"),
        (0, -3600, "Wednesday 31 December 1969 23:00"),
    ] {
        assert_eq!(show(unix, zone), expected);
    }
    assert_eq!(format_date_at("M/d/yyyy H:mm", 1_704_067_200, -18_000), "12/31/2023 19:00");
    assert_eq!(format_date_at("dddd, MMMM d, yyyy h:mm am/pm", 1_704_067_200, 46_800), "Monday, January 1, 2024 1:00 PM");
    for (unix, zone) in [(u64::MAX, i64::MIN), (u64::MAX, i64::MAX), (0, i64::MIN)] {
        let _ = crate::cmd::local_civil(unix, zone);
    }
    for unix in [0, 1_704_067_200, u64::MAX] {
        assert!(crate::cmd::local_offset_secs(unix).unsigned_abs() <= 26 * 3600);
    }
}
