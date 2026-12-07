//! Opaque ids.

use awm_trust::grant::b64u;

/// An opaque URL-safe token of `n` random bytes, as Python's `secrets.token_urlsafe(n)`.
pub fn token(n: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    b64u(&buf)
}

/// The enrolment code alphabet: no 0, O, 1, I or L, so a code read aloud survives.
pub const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// A 5-character enrolment code that a new device shows and Tony types or matches.
pub fn enrol_code() -> String {
    use rand::Rng;
    let mut r = rand::thread_rng();
    (0..5).map(|_| CODE_ALPHABET[r.gen_range(0..CODE_ALPHABET.len())] as char).collect()
}

pub fn is_enrol_code(c: &str) -> bool {
    c.len() == 5 && c.bytes().all(|b| CODE_ALPHABET.contains(&b))
}
