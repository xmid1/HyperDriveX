//! iSCSI text key/value parsing, encoding, and declaration helpers
//! (RFC 7143 section 5.1 / 6.2).

use std::fmt;
use std::net::{IpAddr, SocketAddr};

/// Reserved text constants (RFC 7143 section 6.2).
pub const TEXT_NONE: &str = "None";
pub const TEXT_REJECT: &str = "Reject";
pub const TEXT_IRRELEVANT: &str = "Irrelevant";
pub const TEXT_NOT_UNDERSTOOD: &str = "NotUnderstood";
/// RFC 7143 reserved-format placeholder value.
pub const TEXT_RESERVED: &str = "Reserved";

/// Maximum length of a single iSCSI text key name.
pub const MAX_KEY_LEN: usize = 63;

/// A single `key=value` text pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPair {
    pub key: String,
    pub value: String,
}

/// Errors returned while decoding an iSCSI text blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextError {
    /// A pair does not contain `=`.
    MissingEquals { offset: usize },
    /// A key is empty or contains invalid characters.
    InvalidKey { offset: usize },
    /// A value contains a NUL byte or invalid UTF-8.
    InvalidValue { offset: usize },
    /// A non-final pair was not NUL terminated.
    MissingTerminator { offset: usize },
    /// Data is not valid UTF-8/ASCII text.
    InvalidUtf8 { offset: usize },
}

impl fmt::Display for TextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEquals { offset } => {
                write!(formatter, "text pair at offset {offset} has no '='")
            }
            Self::InvalidKey { offset } => {
                write!(formatter, "text pair at offset {offset} has an invalid key")
            }
            Self::InvalidValue { offset } => {
                write!(formatter, "text value at offset {offset} is invalid")
            }
            Self::MissingTerminator { offset } => {
                write!(
                    formatter,
                    "text pair at offset {offset} is not NUL terminated"
                )
            }
            Self::InvalidUtf8 { offset } => {
                write!(
                    formatter,
                    "text data at offset {offset} is not valid ASCII/UTF-8"
                )
            }
        }
    }
}

impl std::error::Error for TextError {}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key.bytes().all(|byte| {
            byte.is_ascii_graphic() && byte != b'=' && byte != b',' && byte != b'(' && byte != b')'
        })
}

fn parse_single_pair(segment: &[u8], offset: usize) -> Result<TextPair, TextError> {
    let text = std::str::from_utf8(segment).map_err(|_| TextError::InvalidUtf8 { offset })?;
    let Some((key, value)) = text.split_once('=') else {
        return Err(TextError::MissingEquals { offset });
    };
    if !valid_key(key) {
        return Err(TextError::InvalidKey { offset });
    }
    if value.contains('\0') {
        return Err(TextError::InvalidValue { offset });
    }
    Ok(TextPair {
        key: key.to_owned(),
        value: value.to_owned(),
    })
}

/// Parses NUL-terminated `key=value` pairs.
///
/// When `lenient_final` is true the final pair does not need a trailing NUL
/// (RFC 7143 technically requires NUL termination, but some initiators omit
/// the final NUL). Empty segments are rejected.
pub fn parse_text_pairs(data: &[u8], lenient_final: bool) -> Result<Vec<TextPair>, TextError> {
    let mut pairs = Vec::new();
    if data.is_empty() {
        return Ok(pairs);
    }
    let mut offset = 0;
    while offset < data.len() {
        let rest = &data[offset..];
        match rest.iter().position(|&byte| byte == 0) {
            Some(index) => {
                let segment = &rest[..index];
                if segment.is_empty() {
                    return Err(TextError::InvalidKey { offset });
                }
                pairs.push(parse_single_pair(segment, offset)?);
                offset += index + 1;
            }
            None => {
                if !lenient_final {
                    return Err(TextError::MissingTerminator { offset });
                }
                pairs.push(parse_single_pair(rest, offset)?);
                offset = data.len();
            }
        }
    }
    Ok(pairs)
}

/// Encodes borrowed pairs as NUL-terminated `key=value` text.
#[must_use]
pub fn encode_pairs(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in pairs {
        out.extend_from_slice(key.as_bytes());
        out.push(b'=');
        out.extend_from_slice(value.as_bytes());
        out.push(0);
    }
    out
}

/// Encodes owned pairs as NUL-terminated `key=value` text.
#[must_use]
pub fn encode_owned_pairs(pairs: &[(String, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in pairs {
        out.extend_from_slice(key.as_bytes());
        out.push(b'=');
        out.extend_from_slice(value.as_bytes());
        out.push(0);
    }
    out
}

/// Finds the last pair whose key matches case-insensitively (last wins).
#[must_use]
pub fn find_last<'a>(pairs: &'a [TextPair], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|pair| pair.key.eq_ignore_ascii_case(key))
        .map(|pair| pair.value.as_str())
}

/// Returns whether a pair with the given key exists (case-insensitive).
#[must_use]
pub fn contains_key(pairs: &[TextPair], key: &str) -> bool {
    pairs.iter().any(|pair| pair.key.eq_ignore_ascii_case(key))
}

/// Parses an iSCSI boolean value (`Yes` / `No`).
#[must_use]
pub fn parse_bool(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("Yes") {
        Some(true)
    } else if value.eq_ignore_ascii_case("No") {
        Some(false)
    } else {
        None
    }
}

/// Parses a decimal numerical value (digits only, no sign, no whitespace).
#[must_use]
pub fn parse_u64(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<u64>().ok()
}

/// Parses a decimal numerical value into a `u32`.
#[must_use]
pub fn parse_u32(value: &str) -> Option<u32> {
    parse_u64(value).and_then(|parsed| u32::try_from(parsed).ok())
}

/// Splits a comma-separated list value into trimmed non-empty items.
#[must_use]
pub fn split_list(value: &str) -> Vec<&str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect()
}

/// Returns whether `value` is one of the reserved single-token constants
/// that must never be used as a proposed value.
#[must_use]
pub fn is_reserved_proposal(value: &str) -> bool {
    value == TEXT_REJECT || value == TEXT_IRRELEVANT || value == TEXT_NOT_UNDERSTOOD
}

/// Returns whether a value is one of the single-token reserved constants.
#[must_use]
pub fn is_reserved_constant(value: &str) -> bool {
    value == TEXT_NONE
        || value == TEXT_REJECT
        || value == TEXT_IRRELEVANT
        || value == TEXT_NOT_UNDERSTOOD
        || value == TEXT_RESERVED
}

/// Builds the SendTargets response body:
/// `TargetName=<target>\0TargetAddress=<ip>:<port>,<tag>\0`.
#[must_use]
pub fn send_targets_entry(target_name: &str, local_addr: SocketAddr, tag: u16) -> Vec<u8> {
    let port = local_addr.port();
    let address = match local_addr.ip() {
        IpAddr::V4(ip) => format!("{ip}:{port},{tag}"),
        IpAddr::V6(ip) => format!("[{ip}]:{port},{tag}"),
    };
    encode_pairs(&[
        ("TargetName", target_name),
        ("TargetAddress", address.as_str()),
    ])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn strict_and_lenient_parsing() {
        let parsed = parse_text_pairs(b"A=1\0B=two=2\0", false).unwrap();
        assert_eq!(
            parsed,
            vec![
                TextPair {
                    key: "A".into(),
                    value: "1".into()
                },
                TextPair {
                    key: "B".into(),
                    value: "two=2".into()
                }
            ]
        );
        assert!(parse_text_pairs(b"A=1", true).is_ok());
        assert_eq!(
            parse_text_pairs(b"A=1", false),
            Err(TextError::MissingTerminator { offset: 0 })
        );
    }

    #[test]
    fn rejects_malformed_pairs() {
        assert_eq!(
            parse_text_pairs(b"noequals\0", true),
            Err(TextError::MissingEquals { offset: 0 })
        );
        assert_eq!(
            parse_text_pairs(b"=value\0", true),
            Err(TextError::InvalidKey { offset: 0 })
        );
        assert_eq!(
            parse_text_pairs(b"A=1\0\0", true),
            Err(TextError::InvalidKey { offset: 4 })
        );
        assert_eq!(
            parse_text_pairs(b"Bad Key=1\0", true),
            Err(TextError::InvalidKey { offset: 0 })
        );
        assert_eq!(parse_text_pairs(b"", false).unwrap(), Vec::new());
    }

    #[test]
    fn find_last_is_case_insensitive() {
        let pairs = parse_text_pairs(b"Key=one\0key=two\0OTHER=3\0", false).unwrap();
        assert_eq!(find_last(&pairs, "KEY"), Some("two"));
        assert_eq!(find_last(&pairs, "other"), Some("3"));
        assert_eq!(find_last(&pairs, "missing"), None);
        assert!(contains_key(&pairs, "kEy"));
    }

    #[test]
    fn encoding_round_trips() {
        let encoded = encode_pairs(&[("TargetName", "iqn.test:disk"), ("AuthMethod", "None")]);
        let parsed = parse_text_pairs(&encoded, false).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].key, "TargetName");
        assert_eq!(parsed[0].value, "iqn.test:disk");

        let owned = vec![("A".to_owned(), "B".to_owned())];
        assert_eq!(encode_owned_pairs(&owned), b"A=B\0");
    }

    #[test]
    fn helpers_parse_values() {
        assert_eq!(parse_bool("Yes"), Some(true));
        assert_eq!(parse_bool("no"), Some(false));
        assert_eq!(parse_bool("1"), None);
        assert_eq!(parse_u64("1234"), Some(1234));
        assert_eq!(parse_u64("+1"), None);
        assert_eq!(parse_u64(""), None);
        assert_eq!(parse_u32("4294967296"), None);
        assert_eq!(split_list("CRC32C, None,,"), vec!["CRC32C", "None"]);
        assert!(is_reserved_proposal("Reject"));
        assert!(!is_reserved_proposal("None"));
        assert!(is_reserved_constant("NotUnderstood"));
    }

    #[test]
    fn send_targets_entries() {
        let v4: SocketAddr = "127.0.0.1:3260".parse().unwrap();
        let body = send_targets_entry("iqn.2026-01.local.hyperdrive:disk0", v4, 1);
        let parsed = parse_text_pairs(&body, false).unwrap();
        assert_eq!(
            parsed,
            vec![
                TextPair {
                    key: "TargetName".into(),
                    value: "iqn.2026-01.local.hyperdrive:disk0".into()
                },
                TextPair {
                    key: "TargetAddress".into(),
                    value: "127.0.0.1:3260,1".into()
                }
            ]
        );
        let v6: SocketAddr = "[::1]:3261".parse().unwrap();
        let body = send_targets_entry("iqn.2026-01.local.hyperdrive:disk0", v6, 1);
        assert!(body
            .windows(b"[::1]:3261,1\0".len())
            .any(|w| w == b"[::1]:3261,1\0"));
    }
}
