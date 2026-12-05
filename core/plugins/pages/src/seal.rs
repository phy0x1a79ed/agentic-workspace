//! Encrypts a page under its password, inside a page that decrypts it in the visitor's browser.

use std::num::NonZeroU32;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, pbkdf2};

const ROUNDS: u32 = 600_000;

pub fn seal(html: &str, password: &str) -> anyhow::Result<String> {
    let failed = |_| anyhow::anyhow!("cannot encrypt the page");
    let (mut salt, mut nonce, mut key) = ([0u8; 16], [0u8; 12], [0u8; 32]);
    let rng = SystemRandom::new();
    rng.fill(&mut salt).map_err(failed)?;
    rng.fill(&mut nonce).map_err(failed)?;
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(ROUNDS).expect("not zero"), &salt, password.as_bytes(), &mut key);
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &key).map_err(failed)?);
    let mut sealed = html.as_bytes().to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::empty(), &mut sealed).map_err(failed)?;
    Ok(include_str!("unlock.html")
        .replace("{rounds}", &ROUNDS.to_string())
        .replace("{salt}", &STANDARD.encode(salt))
        .replace("{nonce}", &STANDARD.encode(nonce))
        .replace("{sealed}", &STANDARD.encode(sealed)))
}
