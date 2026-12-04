use crate::{input, output};

const SELECT: u16 = 0x70;
const DATA: u16 = 0x71;
/// Status register D. Selecting it afterwards leaves the index on a register
/// whose read has no side effects.
const PARKED: u8 = 0x0d;

/// Read the PC RTC as UTC.
///
/// Port 0x70 is write-only on PC chipsets, so the previous index and NMI mask
/// cannot be read back. Every select keeps bit 7 clear, which leaves NMI
/// delivery enabled as firmware hands it over.
///
/// # Safety
/// The bootstrap CPU must exclusively own the RTC ports with interrupts masked.
/// The platform must supply the Q35 CMOS century byte.
pub unsafe fn unix_seconds() -> Option<u64> {
    let read = |register: u8| {
        output(SELECT, register & 0x7f);
        input(DATA)
    };
    let result = (0..128).find_map(|_| {
        let sample = || {
            if read(0x0a) & 0x80 != 0 {
                return None;
            }
            let values = [0, 2, 4, 7, 8, 9, 0x32, 0x0b].map(read);
            (read(0x0a) & 0x80 == 0).then_some(values)
        };
        let first = sample()?;
        (sample() == Some(first)).then(|| decode(first)).flatten()
    });
    output(SELECT, PARKED);
    result
}

fn decode([second, minute, hour, day, month, year, century, mode]: [u8; 8]) -> Option<u64> {
    if mode & 0x80 != 0 {
        return None;
    }
    let number = |byte: u8| {
        if mode & 4 != 0 {
            Some(u64::from(byte))
        } else {
            let (tens, ones) = (byte >> 4, byte & 15);
            (tens <= 9 && ones <= 9).then_some(u64::from(tens) * 10 + u64::from(ones))
        }
    };
    let result_hour = number(hour & 0x7f)?;
    let hour = if mode & 2 != 0 {
        if hour & 0x80 != 0 || result_hour > 23 {
            return None;
        }
        result_hour
    } else {
        if !(1..=12).contains(&result_hour) {
            return None;
        }
        result_hour % 12 + if hour & 0x80 != 0 { 12 } else { 0 }
    };
    let (second, minute, day, month) = (
        number(second)?,
        number(minute)?,
        number(day)?,
        number(month)?,
    );
    let year = number(century)? * 100 + number(year)?;
    if second > 59 || minute > 59 || !(2000..2100).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    let leap = |year: u64| {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    };
    let month_days = [
        31,
        28 + u64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=month_days[month as usize - 1]).contains(&day) {
        return None;
    }
    let prior_years: u64 = (1970..year).map(|year| 365 + u64::from(leap(year))).sum();
    let prior_months: u64 = month_days[..month as usize - 1].iter().sum();
    Some(((prior_years + prior_months + day - 1) * 24 + hour) * 3600 + minute * 60 + second)
}
