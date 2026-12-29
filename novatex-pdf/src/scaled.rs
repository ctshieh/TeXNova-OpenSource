// SPDX-License-Identifier: GPL-2.0-or-later
//
// Adapted to Rust from parts of tex.web (TeX), whose own notice is:
//   This program is copyright (C) 1982 by D. E. Knuth; all rights are reserved.
//   Modifications are permitted, but only if the resulting file is not
//   named tex.web.
// This file is not tex.web.
// Changed by TeXNova between 2026-12-16 and 2026-12-18.
#![allow(dead_code)]
//! TeX WEB §7 and §26. Dimensions use the original 16-bit fractional unit.

pub const UNITY: i32 = 65_536;
pub const MAX_DIMEN: i32 = (1 << 30) - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Sp,
    Pt,
    In,
    Pc,
    Cm,
    Mm,
    Bp,
    Dd,
    Cc,
    Em(i32),
    Ex(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArithmeticError {
    InvalidDigits,
    DivisionByZero,
    Overflow,
}

fn round_decimals(digits: &[u8]) -> i64 {
    let mut a = 0;
    for digit in digits.iter().take(17).rev() {
        a = (a + i64::from(digit - b'0') * 2 * i64::from(UNITY)) / 10;
    }
    (a + 1) / 2
}

/// Converts the already-scanned sign, magnitude and decimal fraction. The
/// scanner must pass a nonnegative whole part, with the sign given separately.
/// `true` physical units use the document's magnification when supplied.
pub fn dimension(
    negative: bool,
    whole: i32,
    digits: &[u8],
    unit: Unit,
    true_mag: Option<u16>,
) -> Result<i32, ArithmeticError> {
    if whole < 0 || !digits.iter().all(u8::is_ascii_digit) {
        return Err(ArithmeticError::InvalidDigits);
    }

    let unity = i64::from(UNITY);
    let magnitude = i64::from(whole);
    let fraction = round_decimals(digits);
    let value = match unit {
        Unit::Em(metric) | Unit::Ex(metric) => {
            let metric = i64::from(metric);
            magnitude * metric + metric * fraction / unity
        }
        physical => {
            if physical == Unit::Sp && matches!(true_mag, None | Some(1000)) {
                if whole > MAX_DIMEN {
                    return Err(ArithmeticError::Overflow);
                }
                return Ok(if negative { -whole } else { whole });
            }
            let mut fixed = magnitude * unity + fraction;
            if let Some(mag) = true_mag {
                if mag == 0 {
                    return Err(ArithmeticError::DivisionByZero);
                }
                fixed = fixed * 1000 / i64::from(mag);
            }
            let (numerator, denominator) = match physical {
                Unit::Sp => (1, unity),
                Unit::Pt => (1, 1),
                Unit::In => (7227, 100),
                Unit::Pc => (12, 1),
                Unit::Cm => (7227, 254),
                Unit::Mm => (7227, 2540),
                Unit::Bp => (7227, 7200),
                Unit::Dd => (1238, 1157),
                Unit::Cc => (14856, 1157),
                Unit::Em(_) | Unit::Ex(_) => unreachable!(),
            };
            // TeX adjusts the fractional part before attaching it to cur_val.
            // `sp` goes straight to the whole part without rounding.
            let wide = i128::from(fixed) * numerator / i128::from(denominator);
            i64::try_from(wide).map_err(|_| ArithmeticError::Overflow)?
        }
    };
    if value.unsigned_abs() > MAX_DIMEN as u64 {
        return Err(ArithmeticError::Overflow);
    }
    Ok(if negative {
        -(value as i32)
    } else {
        value as i32
    })
}

/// TeX's integer badness calculation for a nonnegative excess and a signed
/// amount of available stretch (or shrink).
pub fn badness(excess: u32, available: i32) -> u16 {
    if excess == 0 {
        return 0;
    }
    if available <= 0 {
        return 10_000;
    }
    let available = available as u32;
    let ratio = if excess <= 7_230_584 {
        excess * 297 / available
    } else if available >= 1_663_497 {
        excess / (available / 297)
    } else {
        excess
    };
    if ratio > 1290 {
        return 10_000;
    }
    ((ratio * ratio * ratio + 131_072) / 262_144) as u16
}
