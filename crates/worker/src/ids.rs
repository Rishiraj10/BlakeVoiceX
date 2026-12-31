//! Pure ULID encoding helpers. Randomness is injected so the wasm runtime can use Web
//! Crypto and tests stay deterministic.

/// Encode a ULID from a Unix-millisecond timestamp and 16 random bytes.
pub fn ulid_from_parts(timestamp_ms: u64, random_bytes: [u8; 16]) -> String {
    ulid::Ulid::from_parts(timestamp_ms, u128::from_be_bytes(random_bytes)).to_string()
}

/// True when `value` is a syntactically valid 26-character Crockford base32 ULID.
pub fn is_ulid(value: &str) -> bool {
    value.len() == 26 && ulid::Ulid::from_string(value).is_ok()
}

/// Produce a random code from `bytes` using an unambiguous uppercase alphabet (no `0/O/1/I`).
pub fn invite_code_from_bytes(bytes: &[u8], len: usize) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut out = String::with_capacity(len);
    for b in bytes.iter().take(len) {
        out.push(ALPHABET[(*b as usize) & 31] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ulid_parts_are_valid_and_sortable() {
        let a = ulid_from_parts(1_700_000_000_000, [1u8; 16]);
        let b = ulid_from_parts(1_700_000_000_001, [2u8; 16]);
        assert!(is_ulid(&a));
        assert!(is_ulid(&b));
        assert!(a < b);
        assert!(!is_ulid("not-a-ulid"));
    }

    #[test]
    fn invite_code_alphabet_and_length() {
        let code = invite_code_from_bytes(&[0, 1, 2, 3, 4, 5, 6, 7], 8);
        assert_eq!(code.len(), 8);
        assert!(code
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
        assert!(!code.chars().any(|c| matches!(c, '0' | 'O' | '1' | 'I')));
    }
}
