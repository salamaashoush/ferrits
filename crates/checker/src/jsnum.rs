//! JavaScript's string-to-number conversions as `jsnum` and the scanner
//! answer them: which strings `${number}` and `${bigint}` placeholders admit.

/// `StrWhiteSpaceChar`: white space and line terminators.
fn is_str_white_space(c: char) -> bool {
    matches!(c, '\t' | '\u{b}' | '\u{c}' | ' ' | '\u{a0}' | '\u{feff}' | '\n' | '\r' | '\u{2028}' | '\u{2029}') || (c > '\u{ff}' && c.is_whitespace())
}

/// `StringToNumber`.
pub(crate) fn string_to_number(s: &str) -> f64 {
    let s = s.trim_matches(is_str_white_space);
    match s {
        "" => return 0.0,
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    let b = s.as_bytes();
    if b.len() > 2 && b[0] == b'0' {
        let radix = match b[1] {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            let mut v = 0f64;
            for &d in &b[2..] {
                match (d as char).to_digit(radix) {
                    Some(x) => v = v * f64::from(radix) + f64::from(x),
                    None => return f64::NAN,
                }
            }
            return v;
        }
    }
    let (negative, unsigned) = match b.first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let Some(normalised) = decimal_literal(unsigned) else { return f64::NAN };
    let v: f64 = normalised.parse().unwrap_or(f64::NAN);
    if negative { -v } else { v }
}

/// `StrUnsignedDecimalLiteral`, rewritten into a form Rust's parser takes:
/// `1.` and `.5` gain the zero they leave out.
fn decimal_literal(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let int = digits(&mut i);
    let mut frac = 0;
    let mut dot = false;
    if i < b.len() && b[i] == b'.' {
        dot = true;
        i += 1;
        frac = digits(&mut i);
    }
    if int == 0 && frac == 0 {
        return None;
    }
    let mantissa_end = i;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let mut out = String::with_capacity(s.len() + 2);
    if int == 0 {
        out.push('0');
    }
    out.push_str(&s[..mantissa_end]);
    if dot && frac == 0 {
        out.push('0');
    }
    out.push_str(&s[mantissa_end..]);
    Some(out)
}

/// `isValidNumberString`.
pub(crate) fn is_valid_number_string(s: &str, round_trip_only: bool) -> bool {
    if s.is_empty() {
        return false;
    }
    let n = string_to_number(s);
    n.is_finite() && (!round_trip_only || crate::binder::number_name(n) == s)
}

/// `isValidBigIntString`: `s` followed by `n` scans as one bigint literal,
/// an optional minus before it, with no separator.
pub(crate) fn is_valid_big_int_string(s: &str, round_trip_only: bool) -> bool {
    let (negative, body) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let b = body.as_bytes();
    if b.is_empty() {
        return false;
    }
    let (radix, digits) = if b.len() > 1 && b[0] == b'0' {
        match b[1] {
            b'x' | b'X' => (16, &body[2..]),
            b'o' | b'O' => (8, &body[2..]),
            b'b' | b'B' => (2, &body[2..]),
            _ => return false,
        }
    } else {
        (10, body)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return false;
    }
    if !round_trip_only {
        return true;
    }
    let decimal = to_decimal(digits, radix);
    let canonical = if negative && decimal != "0" { format!("-{decimal}") } else { decimal };
    canonical == s
}

/// Digits in `radix` as a decimal string, without leading zeros.
fn to_decimal(digits: &str, radix: u32) -> String {
    let mut out: Vec<u8> = vec![0];
    for c in digits.chars() {
        let mut carry = c.to_digit(radix).unwrap_or(0);
        for d in &mut out {
            let v = u32::from(*d) * radix + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            out.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    while out.len() > 1 && out.last() == Some(&0) {
        out.pop();
    }
    out.iter().rev().map(|d| char::from(b'0' + d)).collect()
}

/// `Number::toString` in radix 10: the shortest digits that read back as
/// the number, placed as ECMAScript places them.
pub(crate) fn number_to_string(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_string();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    if v < 0.0 {
        return format!("-{}", number_to_string(-v));
    }
    // Rust's `{:e}` is the shortest round-tripping form, `d.ddde±x`.
    let sci = format!("{v:e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = digits.len() as i64;
    let n = exponent.parse::<i64>().unwrap_or(0) + 1;
    if k <= n && n <= 21 {
        return format!("{digits}{}", "0".repeat((n - k) as usize));
    }
    if 0 < n && n <= 21 {
        let (a, b) = digits.split_at(n as usize);
        return format!("{a}.{b}");
    }
    if -6 < n && n <= 0 {
        return format!("0.{}{digits}", "0".repeat((-n) as usize));
    }
    let e = n - 1;
    let sign = if e < 0 { "-" } else { "+" };
    if k == 1 {
        return format!("{digits}e{sign}{}", e.abs());
    }
    format!("{}.{}e{sign}{}", &digits[..1], &digits[1..], e.abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_strings() {
        assert!(is_valid_number_string("1", false));
        assert!(is_valid_number_string(" 1.5e3 ", false));
        assert!(is_valid_number_string(".5", false));
        assert!(is_valid_number_string("0x1F", false));
        assert!(!is_valid_number_string("1n", false));
        assert!(!is_valid_number_string("inf", false));
        assert!(!is_valid_number_string("Infinity", false));
        assert!(is_valid_number_string("1", true));
        assert!(!is_valid_number_string("1.0", true));
        assert!(!is_valid_number_string("", false));
    }

    #[test]
    fn bigint_strings() {
        assert!(is_valid_big_int_string("123", false));
        assert!(is_valid_big_int_string("-0x1f", false));
        assert!(!is_valid_big_int_string("1.5", false));
        assert!(!is_valid_big_int_string("01", false));
        assert!(!is_valid_big_int_string("1_000", false));
        assert!(is_valid_big_int_string("-31", true));
        assert!(!is_valid_big_int_string("0x1f", true));
        assert!(!is_valid_big_int_string("-0", true));
    }

    #[test]
    fn number_to_string_as_ecmascript() {
        assert_eq!(number_to_string(f64::INFINITY), "Infinity");
        assert_eq!(number_to_string(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(123456789012345680000.0), "123456789012345680000");
        assert_eq!(number_to_string(0.000001), "0.000001");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(number_to_string(1.5e-7), "1.5e-7");
        assert_eq!(number_to_string(4.23), "4.23");
        assert_eq!(number_to_string(-0.0), "0");
    }
}
