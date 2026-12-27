//! Parsing of `application/x-www-form-urlencoded` text, as found in URL query strings.

/// Splits `q` into `(name, value)` pairs on `&` and the first `=`, decoding `+` as a space and
/// `%XX` escapes as bytes. A malformed escape is kept as written, and bytes that don't form
/// UTF-8 become U+FFFD.
pub fn parse(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

/// The value of the first pair named `name`.
pub fn get<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => match (
                bytes.get(i + 1).and_then(hex),
                bytes.get(i + 2).and_then(hex),
            ) {
                (Some(hi), Some(lo)) => {
                    out.push((hi << 4) | lo);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: &u8) -> Option<u8> {
    match *b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_plus_and_percent_escapes_and_keeps_bad_ones() {
        let pairs = parse("a=x+y%20z&b=%41%zz%4&&c&a=second");
        assert_eq!(get(&pairs, "a"), Some("x y z"));
        assert_eq!(get(&pairs, "b"), Some("A%zz%4"));
        assert_eq!(get(&pairs, "c"), Some(""));
        assert_eq!(get(&pairs, "d"), None);
    }
}
