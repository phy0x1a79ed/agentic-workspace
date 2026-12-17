//! The key a harness gives each of its sessions when one process runs many of them.
//!
//! A key is `<subject>.<hmac>`. The plugin signs the subject with a secret that only it holds, so
//! it stores no key and a restart keeps them valid. The subject is the plugin's own: the session
//! id, or a launch id when the key must exist before the session does. A valid key says the
//! plugin issued it. The plugin still checks that the session it names is live.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use hmac::{Hmac, Mac};
use sha2::Sha256;

const SECRET_LEN: usize = 32;

#[derive(Clone)]
pub struct Keys {
    secret: Vec<u8>,
}

impl Keys {
    pub fn new(secret: impl Into<Vec<u8>>) -> Self {
        Self { secret: secret.into() }
    }

    /// The secret in `file`, made on first use and readable by its owner alone.
    pub fn open(file: &Path) -> std::io::Result<Self> {
        match std::fs::read(file) {
            Ok(secret) if secret.len() == SECRET_LEN => return Ok(Self { secret }),
            Ok(_) => return Err(std::io::Error::other(format!("{} is not a {SECRET_LEN}-byte secret", file.display()))),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            Err(_) => {}
        }
        let mut secret = vec![0u8; SECRET_LEN];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut secret)?;
        std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(file)?.write_all(&secret)?;
        Ok(Self { secret })
    }

    fn mac(&self, subject: &str) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("HMAC takes any key length");
        mac.update(subject.as_bytes());
        mac
    }

    pub fn sign(&self, subject: &str) -> String {
        let tag: String = self.mac(subject).finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
        format!("{subject}.{tag}")
    }

    /// The subject `key` was signed for, or None for a key this secret did not sign.
    pub fn verify<'a>(&self, key: &'a str) -> Option<&'a str> {
        let (subject, tag) = key.rsplit_once('.')?;
        if tag.len() != 64 || !tag.is_ascii() {
            return None;
        }
        let tag: Vec<u8> = (0..tag.len()).step_by(2).map(|i| u8::from_str_radix(&tag[i..i + 2], 16).ok()).collect::<Option<_>>()?;
        self.mac(subject).verify_slice(&tag).ok().map(|()| subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DeepSeek fork signs its own sessions' keys in TypeScript, so this vector is shared.
    #[test]
    fn a_key_verifies_only_under_its_secret_and_subject() {
        let keys = Keys::new(b"0123456789abcdef0123456789abcdef".to_vec());
        let key = keys.sign("ds00ff");
        assert_eq!(key, GOLDEN);
        assert_eq!(keys.verify(&key), Some("ds00ff"));
        assert_eq!(Keys::new(b"another".to_vec()).verify(&key), None);
        assert_eq!(keys.verify(&key.replace("ds00ff", "ds00fe")), None, "another session's id");
        for bad in ["", "ds00ff", "ds00ff.", "ds00ff.zz", &key[..key.len() - 2]] {
            assert_eq!(keys.verify(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_secret_is_made_once_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.key");
        let key = Keys::open(&file).unwrap().sign("x");
        assert_eq!(Keys::open(&file).unwrap().verify(&key), Some("x"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    const GOLDEN: &str = "ds00ff.65b883ab3e2cf7b9a51e800ca53146f1f919d88314352bb60f6cd861f1b611cd";
}
