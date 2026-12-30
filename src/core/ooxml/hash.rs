//! Password hashing used by Office's editing-restriction verifiers.

#[cfg(test)]
use sha1::Sha1;
use sha2::{Digest, Sha512};

/// Spin count written to every protection element this engine creates.
pub(crate) const SPIN_COUNT: u32 = 100_000;

/// The raw-password input: the password encoded as UTF-16LE.
pub(crate) fn raw_input(password: &str) -> Vec<u8> {
    password.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// The input Word hashes: the legacy key's bytes written low byte first as eight uppercase
/// hex digits, encoded as UTF-16LE.
pub(crate) fn word_input(password: &str) -> Vec<u8> {
    legacy_key_reversed_hex(password)
        .bytes()
        .flat_map(|b| [b, 0])
        .collect()
}

/// Salted, iterated SHA-512 (ECMA-376 Part 4, §2.15.1.28 / [MS-OFFCRYPTO] §2.4.2.4).
pub(crate) fn sha512_spin(salt: &[u8], input: &[u8], spin_count: u32) -> [u8; 64] {
    let mut first = Sha512::new();
    first.update(salt);
    first.update(input);
    let mut digest = [0u8; 64];
    digest.copy_from_slice(&first.finalize()[..]);

    for i in 0..spin_count {
        let mut hasher = Sha512::new();
        hasher.update(digest);
        hasher.update(i.to_le_bytes());
        digest.copy_from_slice(&hasher.finalize()[..]);
    }
    digest
}

/// Excel sheet/workbook protection and PowerPoint's modify verifier use the raw password.
pub(crate) fn protection_hash(password: &str, salt: &[u8]) -> [u8; 64] {
    sha512_spin(salt, &raw_input(password), SPIN_COUNT)
}

/// Word's document protection hashes the legacy key's reversed hex form.
pub(crate) fn word_protection_hash(password: &str, salt: &[u8]) -> [u8; 64] {
    sha512_spin(salt, &word_input(password), SPIN_COUNT)
}

/// The 32-bit legacy key from ECMA-376 Part 4 §2.15.1.28.
pub(crate) fn legacy_key(password: &str) -> u32 {
    const INITIAL_CODE: [u32; 15] = [
        0xE1F0, 0x1D0F, 0xCC9C, 0x84C0, 0x110C, 0x0E10, 0xF1CE, 0x313E, 0x1872, 0xE139,
        0xD40F, 0x84F9, 0x280C, 0xA96A, 0x4EC3,
    ];
    const MATRIX: [[u32; 7]; 15] = [
        [0xAEFC, 0x4DD9, 0x9BB2, 0x2745, 0x4E8A, 0x9D14, 0x2A09],
        [0x7B61, 0xF6C2, 0xFDA5, 0xEB6B, 0xC6F7, 0x9DCF, 0x2BBF],
        [0x4563, 0x8AC6, 0x05AD, 0x0B5A, 0x16B4, 0x2D68, 0x5AD0],
        [0x0375, 0x06EA, 0x0DD4, 0x1BA8, 0x3750, 0x6EA0, 0xDD40],
        [0xD849, 0xA0B3, 0x5147, 0xA28E, 0x553D, 0xAA7A, 0x44D5],
        [0x6F45, 0xDE8A, 0xAD35, 0x4A4B, 0x9496, 0x390D, 0x721A],
        [0xEB23, 0xC667, 0x9CEF, 0x29FF, 0x53FE, 0xA7FC, 0x5FD9],
        [0x47D3, 0x8FA6, 0x0F6D, 0x1EDA, 0x3DB4, 0x7B68, 0xF6D0],
        [0xB861, 0x60E3, 0xC1C6, 0x93AD, 0x377B, 0x6EF6, 0xDDEC],
        [0x45A0, 0x8B40, 0x06A1, 0x0D42, 0x1A84, 0x3508, 0x6A10],
        [0xAA51, 0x4483, 0x8906, 0x022D, 0x045A, 0x08B4, 0x1168],
        [0x76B4, 0xED68, 0xCAF1, 0x85C3, 0x1BA7, 0x374E, 0x6E9C],
        [0x3730, 0x6E60, 0xDCC0, 0xA9A1, 0x4363, 0x86C6, 0x1DAD],
        [0x3331, 0x6662, 0xCCC4, 0x89A9, 0x0373, 0x06E6, 0x0DCC],
        [0x1021, 0x2042, 0x4084, 0x8108, 0x1231, 0x2462, 0x48C4],
    ];

    if password.is_empty() {
        return 0;
    }

    // Only the first fifteen UTF-16 code units count; each is reduced to one byte: its low
    // byte unless that is zero, in which case its high byte.
    let chars: Vec<u8> = password
        .encode_utf16()
        .take(15)
        .map(|unit| {
            let low = (unit & 0xFF) as u8;
            if low != 0 { low } else { (unit >> 8) as u8 }
        })
        .collect();

    let mut high = INITIAL_CODE[chars.len() - 1];
    let mut line = 15 - chars.len();
    for &c in &chars {
        let mut ch = c as u32;
        for &xor in &MATRIX[line] {
            if ch & 1 == 1 {
                high ^= xor;
            }
            ch >>= 1;
        }
        line += 1;
    }

    fn rotate(value: u32) -> u32 {
        let carry = if value & 0x4000 != 0 { 1 } else { 0 };
        carry | ((value << 1) & 0x7FFF)
    }

    let mut verifier: u32 = 0;
    for &c in chars.iter().rev() {
        verifier = rotate(verifier) ^ (c as u32);
    }
    verifier = rotate(verifier) ^ (chars.len() as u32);
    verifier ^= 0xCE4B;

    (verifier & 0xFFFF) | ((high & 0xFFFF) << 16)
}

/// The legacy key as eight uppercase hex digits, low byte first: `Example` is 0x64CEED7E,
/// written `7EEDCE64`.
pub(crate) fn legacy_key_reversed_hex(password: &str) -> String {
    let key = legacy_key(password);
    format!(
        "{:02X}{:02X}{:02X}{:02X}",
        key & 0xFF,
        (key >> 8) & 0xFF,
        (key >> 16) & 0xFF,
        (key >> 24) & 0xFF
    )
}

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, as used in OOXML attributes.
pub(crate) fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(BASE64_ALPHABET[(b0 >> 2) as usize] as char);
        out.push(BASE64_ALPHABET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(BASE64_ALPHABET[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_ALPHABET[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    fn value(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
            b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().filter(|&&b| b == b'=').count();
        let mut acc: u32 = 0;
        for (i, &b) in chunk.iter().enumerate() {
            let v = if b == b'=' {
                if i < 4 - pad { return None; }
                0
            } else {
                value(b)?
            };
            acc = (acc << 6) | v;
        }
        out.push((acc >> 16) as u8);
        if pad < 2 {
            out.push((acc >> 8) as u8);
        }
        if pad < 1 {
            out.push(acc as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha1_spin(salt: &[u8], input: &[u8], spin_count: u32) -> Vec<u8> {
        let mut first = Sha1::new();
        first.update(salt);
        first.update(input);
        let mut digest = first.finalize().to_vec();
        for i in 0..spin_count {
            let mut hasher = Sha1::new();
            hasher.update(&digest);
            hasher.update(i.to_le_bytes());
            digest = hasher.finalize().to_vec();
        }
        digest
    }

    #[test]
    fn legacy_key_example_vector() {
        assert_eq!(legacy_key("Example"), 0x64CE_ED7E);
        assert_eq!(legacy_key_reversed_hex("Example"), "7EEDCE64");
        assert_eq!(legacy_key(""), 0);
    }

    #[test]
    fn excel_protection_hash_vectors() {
        let cases = [
            (
                "RElIfsf9kSjmBpDDF1/yYw==",
                "AdfKIZpPEH+4QcgDWhpgSrpvVbOvPAweIOKNP0PE37c29282yw33tnioGtXPeCoNW64YkfUz1IMtzQiDgJ5tiQ==",
            ),
            (
                "EU1L/Vx6IKs4X01baDj7cA==",
                "fD3ogrY5c/X9wfu5sgpkMtxairV7M8X1/qhrAZ9yn7CB57NnglKfMhhxLxbxi3dTbo/M8P283AnDivRLUTyjMw==",
            ),
        ];
        for (salt_b64, expected) in cases {
            let salt = base64_decode(salt_b64).unwrap();
            let digest = protection_hash("Test1234", &salt);
            assert_eq!(base64_encode(&digest), expected);
        }
    }

    #[test]
    fn word_protection_hash_vectors() {
        let cases = [
            (
                "Test1234",
                "FwDUKkAXfuqJRXdZ9HWhLQ==",
                "PunnoemtQMIH3YUbtCgyy5dyXCs=",
            ),
            (
                "Abc!2345",
                "+QUwiXoyHFH0RvvBm3b7hg==",
                "aWORjqRGssX+g9CsmtQkRIW55Nk=",
            ),
        ];
        for (password, salt_b64, expected) in cases {
            let salt = base64_decode(salt_b64).unwrap();
            let input = word_input(password);
            let digest = sha1_spin(&salt, &input, 0);
            assert_eq!(base64_encode(&digest), expected);
        }
    }

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_decode("Zm9vYmFy").unwrap(), b"foobar");
    }
}
