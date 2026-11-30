//! Opaque ids.

use awm_trust::grant::b64u;

/// An opaque URL-safe token of `n` random bytes, as Python's `secrets.token_urlsafe(n)`.
pub fn token(n: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    b64u(&buf)
}
