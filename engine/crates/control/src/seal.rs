//! Sealing device passwords.
//!
//! A password typed into the console is encrypted here at once, with a key
//! made on the first start that only this service and the runtimes can read.
//! What is stored and published is the sealed form. A runtime opens one when it
//! connects to the device; this service only to seal it again under another
//! key, when a backup is restored.
//!
//! `gateway/internal/seal` is the other half, and `testdata/seal-vectors.json`
//! holds the two together.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};

/// Names the scheme: AES-256-GCM, the nonce before the ciphertext.
const PREFIX: &str = "v1.";

/// Authenticated with every password, so that something else ever encrypted
/// with this key could not be passed off as one.
const PURPOSE: &[u8] = b"uns device password";

pub struct Sealer {
    key: LessSafeKey,
    /// As it was read, for a backup to hold.
    text: String,
}

impl Sealer {
    /// From a key written as 64 hexadecimal digits.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let wrong = || "the password key is not 64 hexadecimal digits".to_string();
        if text.len() != 64 || !text.is_ascii() {
            return Err(wrong());
        }
        let bytes: Vec<u8> = (0..64)
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
            .collect::<Result<_, _>>()
            .map_err(|_| wrong())?;
        let key = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| wrong())?;
        Ok(Self {
            key: LessSafeKey::new(key),
            text: text.to_string(),
        })
    }

    /// The key as it is written, for the backup that holds it.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What was sealed with this key; `None` of anything else.
    pub fn open(&self, sealed: &str) -> Option<String> {
        let bytes = STANDARD.decode(sealed.strip_prefix(PREFIX)?).ok()?;
        let (nonce, text) = bytes.split_at_checked(NONCE_LEN)?;
        let mut text = text.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let plain = self
            .key
            .open_in_place(nonce, Aad::from(PURPOSE), &mut text)
            .ok()?;
        String::from_utf8(plain.to_vec()).ok()
    }

    pub fn seal(&self, password: &str) -> String {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("the system random source");
        self.seal_with(nonce, password)
    }

    fn seal_with(&self, nonce: [u8; NONCE_LEN], password: &str) -> String {
        let mut text = password.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(PURPOSE),
                &mut text,
            )
            .expect("a password is far below the cipher's limit");
        let mut out = nonce.to_vec();
        out.append(&mut text);
        format!("{PREFIX}{}", STANDARD.encode(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../../testdata/seal-vectors.json")).unwrap()
    }

    /// The gateway opens exactly these.
    #[test]
    fn seals_what_the_gateway_opens() {
        let v = vectors();
        let sealer = Sealer::parse(v["key"].as_str().unwrap()).unwrap();
        let cases = v["cases"].as_array().unwrap();
        assert!(cases.len() >= 3);
        for c in cases {
            let hex = c["nonce"].as_str().unwrap();
            let mut nonce = [0u8; NONCE_LEN];
            for (i, b) in nonce.iter_mut().enumerate() {
                *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
            }
            let password = c["password"].as_str().unwrap();
            assert_eq!(sealer.seal_with(nonce, password), c["sealed"]);
        }
    }

    /// The same nonce twice under one key gives the key away.
    #[test]
    fn never_seals_the_same_way_twice() {
        let sealer = Sealer::parse(&"0f".repeat(32)).unwrap();
        assert_ne!(sealer.seal("one"), sealer.seal("one"));
    }

    #[test]
    fn a_key_that_is_not_one_is_refused() {
        for bad in ["", "0f", &"zz".repeat(32), &"é".repeat(32)] {
            assert!(Sealer::parse(bad).is_err(), "{bad:?}");
        }
    }
}
