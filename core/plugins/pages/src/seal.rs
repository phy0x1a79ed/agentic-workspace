//! Encrypts a page under a secret, inside a page that decrypts it in the visitor's browser.
//! The secret is the page's password, or the random key its link carries after `#`.

use std::num::NonZeroU32;

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, pbkdf2};

/// PBKDF2 rounds: they make each guess at a secret cost the guesser as much as a visitor's one try.
const ROUNDS: u32 = 600_000;

fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(b)
}

/// A page id: 16 base64url characters, 96 random bits.
pub fn new_id() -> anyhow::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random::<12>()?))
}

/// A link key: 8 base64url characters, 48 random bits, stretched by the rounds.
pub fn new_key() -> anyhow::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random::<6>()?))
}

pub fn seal(html: &str, secret: &str) -> anyhow::Result<String> {
    let failed = |_| anyhow::anyhow!("cannot encrypt the page");
    let (salt, nonce) = (random::<16>()?, random::<12>()?);
    let mut key = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(ROUNDS).expect("not zero"), &salt, secret.as_bytes(), &mut key);
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).map_err(failed)?);
    let mut sealed = html.as_bytes().to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::empty(), &mut sealed).map_err(failed)?;
    Ok(include_str!("shell.html")
        .replace("{rounds}", &ROUNDS.to_string())
        .replace("{salt}", &STANDARD.encode(salt))
        .replace("{nonce}", &STANDARD.encode(nonce))
        .replace("{sealed}", &STANDARD.encode(sealed)))
}

/// The page nginx serves for an id with no page: the same shell over random bytes, which no secret opens.
pub fn decoy() -> anyhow::Result<String> {
    seal(&URL_SAFE_NO_PAD.encode(random::<4096>()?), &URL_SAFE_NO_PAD.encode(random::<32>()?))
}
