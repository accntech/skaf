//! Calendar arithmetic for Excel's default 1900 date system, including its
//! fictitious February 29. Serial zero is displayed as January 0, 1900.
use super::super::Scalar;

const MAX_SERIAL: i64 = 2_958_465;

fn leap(year: i64) -> bool {
    year == 1900 || (year % 4 == 0 && (year % 100 != 0 || year % 400 == 0))
}

fn month_len(year: i64, month: i64) -> i64 {
    match month {
        2 => {
            if leap(year) {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_before_year(year: i64) -> i64 {
    let previous = year - 1;
    previous * 365 + previous.div_euclid(4) - previous.div_euclid(100)
        + previous.div_euclid(400)
        + i64::from(year > 1900)
}

pub(super) fn date(year: f64, month: f64, day: f64) -> Result<i64, Scalar> {
    let (mut year, month, day) = (year.trunc(), month.trunc(), day.trunc());
    if !(0. ..10_000.).contains(&year)
        || month.abs() > i32::MAX as f64
        || day.abs() > i32::MAX as f64
    {
        return Err(Scalar::Error("#NUM!"));
    }
    if year < 1900. {
        year += 1900.;
    }
    let month = month as i64 - 1;
    let year = year as i64 + month.div_euclid(12);
    let month = month.rem_euclid(12) + 1;
    let serial = days_before_year(year) - days_before_year(1900)
        + (1..month).map(|m| month_len(year, m)).sum::<i64>()
        + day as i64;
    if !(0..=MAX_SERIAL).contains(&serial) {
        return Err(Scalar::Error("#NUM!"));
    }
    Ok(serial)
}

pub(super) fn parts(serial: f64) -> Result<(i64, i64, i64), Scalar> {
    if !(0. ..(MAX_SERIAL + 1) as f64).contains(&serial) {
        return Err(Scalar::Error("#NUM!"));
    }
    let serial = serial as i64;
    if serial == 0 {
        return Ok((1900, 1, 0));
    }
    let ordinal = days_before_year(1900) + serial - 1;
    let (mut lo, mut hi) = (1900, 10000);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if days_before_year(mid) <= ordinal {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut day = ordinal - days_before_year(lo) + 1;
    let mut month = 1;
    while day > month_len(lo, month) {
        day -= month_len(lo, month);
        month += 1;
    }
    Ok((lo, month, day))
}

pub(super) fn time(hours: f64, minutes: f64, seconds: f64) -> Result<f64, Scalar> {
    let (h, m, s) = (hours.trunc(), minutes.trunc(), seconds.trunc());
    if [h, m, s].iter().any(|&n| n > 32767.) {
        return Err(Scalar::Error("#NUM!"));
    }
    let total = h * 3600. + m * 60. + s;
    if total < 0. {
        return Err(Scalar::Error("#NUM!"));
    }
    Ok((total % 86400.) / 86400.)
}

pub(super) fn seconds(serial: f64) -> Result<i64, Scalar> {
    if serial < 0. || !serial.is_finite() {
        return Err(Scalar::Error("#NUM!"));
    }
    Ok((serial.fract() * 86400.).round() as i64 % 86400)
}

pub(super) fn days360(start: f64, end: f64, european: bool) -> Result<i64, Scalar> {
    let (sy, sm, mut sd) = parts(start)?;
    let (ey, mut em, mut ed) = parts(end)?;
    if european {
        sd = sd.min(30);
        ed = ed.min(30);
    } else {
        if sd == month_len(sy, sm) {
            sd = 30;
        }
        if ed == 31 {
            if sd < 30 {
                em += 1;
                ed = 1;
            } else {
                ed = 30;
            }
        }
    }
    Ok((ey - sy) * 360 + (em - sm) * 30 + ed - sd)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_boundaries() {
        for (n, ymd) in [
            (1, (1900, 1, 1)),
            (59, (1900, 2, 28)),
            (60, (1900, 2, 29)),
            (61, (1900, 3, 1)),
            (36585, (2000, 2, 29)),
            (MAX_SERIAL, (9999, 12, 31)),
        ] {
            assert_eq!(parts(n as f64).unwrap(), ymd);
            assert_eq!(date(ymd.0 as f64, ymd.1 as f64, ymd.2 as f64).unwrap(), n);
        }
        assert_eq!(date(0., 3., 0.).unwrap(), 60);
        assert_eq!(
            date(2000., 0., 31.).unwrap(),
            date(1999., 12., 31.).unwrap()
        );
    }
}
