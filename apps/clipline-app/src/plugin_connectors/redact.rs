const REPLACEMENT: &str = "[REDACTED]";
/// Known HTTP `Authorization` schemes and whether they accept comma-separated
/// `key=value` auth parameters (e.g. RFC 7616 Digest / Rails Token / OAuth).
const AUTH_SCHEMES: &[(&str, bool)] = &[
    ("bearer", false),
    ("basic", false),
    ("token", true),
    ("digest", true),
    ("oauth", true),
    ("bot", false),
    ("apikey", false),
    ("negotiate", false),
    ("ntlm", false),
];
const SECRET_KEYS: &[&str] = &[
    "token",
    "access_token",
    "entitlement",
    "password",
    "authorization",
    "x-riot-entitlements-jwt",
    "puuid",
    "subject",
];

pub(super) fn redact(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut result = String::with_capacity(bytes.len());
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if let Some((start, end)) = secret_at(bytes, cursor) {
            result.push_str(&line[copied..start]);
            result.push_str(REPLACEMENT);
            copied = end;
            cursor = end;
        } else if base64url(bytes[cursor]) {
            // Skip the already-scanned word so a long near-match cannot
            // cause a fresh scan from each internal "eyJ".
            while cursor < bytes.len() && base64url(bytes[cursor]) {
                cursor += 1;
            }
        } else {
            cursor += 1;
        }
    }
    result.push_str(&line[copied..]);
    result
}

fn secret_at(bytes: &[u8], cursor: usize) -> Option<(usize, usize)> {
    let rest = &bytes[cursor..];
    let boundary = cursor == 0 || !base64url(bytes[cursor - 1]);
    if !boundary {
        return None;
    }
    if let Some(value) = bearer_value(rest) {
        if let Some((start, end)) = simple_value_span(&rest[value..]) {
            return Some((cursor + value + start, cursor + value + end));
        }
    }
    if rest.starts_with(b"eyJ") {
        if let Some(end) = jwt_end(rest) {
            return Some((cursor, cursor + end));
        }
    }
    let quoted = rest.first() == Some(&b'"');
    let key = &rest[usize::from(quoted)..];
    for label in SECRET_KEYS {
        if !key
            .get(..label.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(label.as_bytes()))
        {
            continue;
        }
        let mut end = label.len() + usize::from(quoted);
        if quoted {
            if rest.get(end) != Some(&b'"') {
                continue;
            }
            end += 1;
        }
        end += space_len(&rest[end..]);
        if !matches!(rest.get(end), Some(b':' | b'=')) {
            continue;
        }
        end += 1;
        end += space_len(&rest[end..]);
        if let Some(&quote @ (b'"' | b'\'')) = rest.get(end) {
            let start = end + 1;
            return Some((
                cursor + start,
                cursor + start + quoted_value_end(&rest[start..], quote),
            ));
        }
        if *label == "authorization" {
            let allows_params = match auth_scheme_value(&rest[end..]) {
                Some((value, allows_params)) => {
                    end += value;
                    allows_params
                }
                None => false,
            };
            let len = auth_value_end(&rest[end..], allows_params);
            if len > 0 {
                return Some((cursor + end, cursor + end + len));
            }
            continue;
        }
        if let Some(value) = bearer_value(&rest[end..]) {
            end += value;
        }
        if let Some((start, finish)) = simple_value_span(&rest[end..]) {
            return Some((cursor + end + start, cursor + end + finish));
        }
    }
    None
}

fn base64url(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn jwt_end(bytes: &[u8]) -> Option<usize> {
    let mut end = 0;
    for segment in 0..3 {
        let len = bytes[end..].iter().take_while(|b| base64url(**b)).count();
        if len == 0 {
            return None;
        }
        end += len;
        if segment < 2 {
            if bytes.get(end) != Some(&b'.') {
                return None;
            }
            end += 1;
        }
    }
    Some(end)
}

fn space_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count()
}

fn simple_value_span(bytes: &[u8]) -> Option<(usize, usize)> {
    if let Some(&quote @ (b'"' | b'\'')) = bytes.first() {
        let inner = quoted_value_end(&bytes[1..], quote);
        return Some((1, 1 + inner));
    }
    let len = value_end(bytes);
    (len > 0).then_some((0, len))
}

fn auth_scheme_value(bytes: &[u8]) -> Option<(usize, bool)> {
    for &(scheme, allows_params) in AUTH_SCHEMES {
        let len = scheme.len();
        if bytes
            .get(..len)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme.as_bytes()))
        {
            let spaces = space_len(&bytes[len..]);
            if spaces > 0 && auth_value_end(&bytes[len + spaces..], allows_params) > 0 {
                return Some((len + spaces, allows_params));
            }
        }
    }
    None
}

fn auth_atom_end(bytes: &[u8]) -> usize {
    if let Some(&quote @ (b'"' | b'\'')) = bytes.first() {
        let inner = quoted_value_end(&bytes[1..], quote);
        return (1 + inner + usize::from(bytes.get(1 + inner) == Some(&quote))).min(bytes.len());
    }
    let mut len = value_end(bytes);
    // Only consume an attached quoted string for `param="value"`, never a
    // closing quote immediately following a bare credential inside JSON.
    if len > 0 && bytes[len - 1] == b'=' {
        if let Some(&quote @ (b'"' | b'\'')) = bytes.get(len) {
            let inner = quoted_value_end(&bytes[len + 1..], quote);
            len = (len + 1 + inner + usize::from(bytes.get(len + 1 + inner) == Some(&quote)))
                .min(bytes.len());
        }
    }
    len
}

fn auth_value_end(bytes: &[u8], allows_params: bool) -> usize {
    let mut pos = auth_atom_end(bytes);
    if pos == 0 || !allows_params || !bytes[..pos].contains(&b'=') {
        return pos;
    }
    while bytes.get(pos) == Some(&b',') {
        let after_comma = pos + 1 + space_len(&bytes[pos + 1..]);
        let key_len = bytes[after_comma..]
            .iter()
            .take_while(|b| base64url(**b))
            .count();
        if key_len == 0 || bytes.get(after_comma + key_len) != Some(&b'=') {
            break;
        }
        let next_len = auth_atom_end(&bytes[after_comma..]);
        if next_len == 0 {
            break;
        }
        pos = after_comma + next_len;
    }
    pos
}

fn bearer_value(bytes: &[u8]) -> Option<usize> {
    let scheme = bytes.get(..6)?;
    if !scheme.eq_ignore_ascii_case(b"bearer") {
        return None;
    }
    let spaces = space_len(&bytes[6..]);
    (spaces > 0).then_some(6 + spaces)
}

fn value_end(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .position(|b| b.is_ascii_whitespace() || b"&,\"';]}<>".contains(b))
        .unwrap_or(bytes.len())
}

fn quoted_value_end(bytes: &[u8], quote: u8) -> usize {
    let mut escaped = false;
    for (i, byte) in bytes.iter().copied().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == quote {
            return i;
        } else if byte == b'\\' {
            escaped = true;
        }
    }
    bytes.len()
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
