type Date = (u32, u32, u32, u32, u32);

pub fn iso_date((year, month, day, hour, minute): Date) -> String {
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:00Z")
}

fn valid((year, month, day, hour, minute): Date) -> bool {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    [31, 28 + u32::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        .get(month.wrapping_sub(1) as usize)
        .is_some_and(|&length| (1..=length).contains(&day) && hour < 24 && minute < 60)
}

fn timestamp(s: &str) -> Option<Date> {
    let bytes = s.as_bytes();
    let number = |start, end| {
        let span = bytes.get(start..end)?;
        if span.iter().all(u8::is_ascii_digit) { std::str::from_utf8(span).ok()?.parse::<u32>().ok() } else { None }
    };
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
        return None;
    }
    let (hour, min) = if bytes.len() > 10 {
        if !matches!(bytes.get(10), Some(b'T' | b' ')) || bytes.get(13) != Some(&b':') {
            return None;
        }
        (number(11, 13)?, number(14, 16)?)
    } else {
        (0, 0)
    };
    let result = (number(0, 4)?, number(5, 7)?, number(8, 10)?, hour, min);
    valid(result).then_some(result)
}

pub fn date_words(s: &str) -> Option<String> {
    let (year, month, day, hour, minute) = timestamp(s)?;
    Some(format!(r"\yr{year}\mo{month}\dy{day}\hr{hour}\min{minute}"))
}

pub fn dttm_to_iso(bits: u32) -> Option<String> {
    let field = |shift: u32, mask: u32| (bits >> shift) & mask;
    let date = (1900 + field(20, 511), field(16, 15), field(11, 31), field(6, 31), field(0, 63));
    valid(date).then(|| iso_date(date))
}

pub fn iso_to_dttm(s: &str) -> Option<u32> {
    let (year, month, day, hour, minute) = timestamp(s)?;
    if !(1900..=2411).contains(&year) {
        return None;
    }
    let (y, m) = if month < 3 { (year - 1, month + 12) } else { (year, month) };
    // Zeller's congruence, translated from Saturday to Sunday as zero.
    let weekday = (day + (13 * (m + 1)) / 5 + y + y / 4 + 6 * (y / 100) + y / 400 + 6) % 7;
    Some((weekday << 29) | ((year - 1900) << 20) | (month << 16) | (day << 11) | (hour << 6) | minute)
}
