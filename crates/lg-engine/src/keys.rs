//! API keys (BUILD_README §2 "API key"; D78): 256 bits from the operating system, shown
//! once, stored only as HMAC-SHA-256 under a pepper kept outside the database.
//!
//! A key reads `lg_live_` or `lg_test_` followed by 64 lowercase hex characters, so it is
//! told apart from a person's token at a glance, and a leaked one is easy to search for.

use std::fmt;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use thiserror::Error;

/// Whether a key is for real money or for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyMode {
    /// `lg_live_…`
    Live,
    /// `lg_test_…`
    Test,
}

impl KeyMode {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            KeyMode::Live => "live",
            KeyMode::Test => "test",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            KeyMode::Live => "lg_live_",
            KeyMode::Test => "lg_test_",
        }
    }
}

/// Why a key can't be made or checked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KeyError {
    /// The pepper is too short, or its version isn't above zero.
    #[error("a pepper is at least 32 bytes, and its version is above zero")]
    BadPepper,
    /// The operating system gave no randomness.
    #[error("no randomness from the operating system: {0}")]
    NoRandomness(String),
}

/// The secret every key's HMAC is taken under. Kept outside the database (config), so a
/// copy of the database alone can't test guesses.
#[derive(Clone)]
pub struct Pepper {
    version: i16,
    secret: Vec<u8>,
}

impl fmt::Debug for Pepper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Pepper {{ version: {}, secret: <hidden> }}",
            self.version
        )
    }
}

impl Pepper {
    /// The shortest secret accepted, in bytes.
    pub const MIN_LEN: usize = 32;

    /// A pepper with its version, which is stored beside every key made under it.
    pub fn new(version: i16, secret: Vec<u8>) -> Result<Self, KeyError> {
        if version <= 0 || secret.len() < Self::MIN_LEN {
            return Err(KeyError::BadPepper);
        }
        Ok(Pepper { version, secret })
    }

    /// The version stored with each key.
    pub fn version(&self) -> i16 {
        self.version
    }

    /// HMAC-SHA-256 of `key` under this pepper.
    pub fn hmac(&self, key: &str) -> Result<[u8; 32], KeyError> {
        // HMAC takes a key of any length, so this never fails for a pepper `new` made.
        let mut mac =
            <Hmac<Sha256> as Mac>::new_from_slice(&self.secret).map_err(|_| KeyError::BadPepper)?;
        mac.update(key.as_bytes());
        Ok(mac.finalize().into_bytes().into())
    }
}

/// A key just made: shown once, then only its HMAC remains.
#[derive(Clone, PartialEq, Eq)]
pub struct MintedKey {
    /// The key, for the organisation. Never stored, never logged.
    pub key: String,
    /// What is stored.
    pub hmac: [u8; 32],
}

impl fmt::Debug for MintedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MintedKey { key: <hidden> }")
    }
}

/// Makes a key from 32 bytes of the operating system's randomness.
pub fn mint(mode: KeyMode, pepper: &Pepper) -> Result<MintedKey, KeyError> {
    let key = format!("{}{}", mode.prefix(), random_hex::<32>()?);
    let hmac = pepper.hmac(&key)?;
    Ok(MintedKey { key, hmac })
}

/// The mode, if `text` has the form of an API key. Anything else (a person's token, say)
/// is not one.
pub fn mode_of(text: &str) -> Option<KeyMode> {
    [KeyMode::Live, KeyMode::Test].into_iter().find(|mode| {
        text.strip_prefix(mode.prefix()).is_some_and(|rest| {
            rest.len() == 64
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    })
}

/// A random, opaque label for a new account: `lg-` and 16 hex characters.
pub fn account_hint() -> Result<String, KeyError> {
    Ok(format!("lg-{}", random_hex::<8>()?))
}

/// A new agent's registration id: `reg-` and 32 hex characters. Every signature of the
/// agent is bound to it, so it is never used twice.
pub fn registration_id() -> Result<String, KeyError> {
    Ok(format!("reg-{}", random_hex::<16>()?))
}

fn random_hex<const N: usize>() -> Result<String, KeyError> {
    let mut bytes = [0u8; N];
    getrandom::getrandom(&mut bytes).map_err(|e| KeyError::NoRandomness(e.to_string()))?;
    Ok(hex::encode(bytes))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn pepper(byte: u8) -> Pepper {
        Pepper::new(1, vec![byte; 32]).unwrap()
    }

    #[test]
    fn key_02_a_key_is_its_mode_and_256_bits_of_hex_and_only_its_hmac_is_kept() {
        let minted = mint(KeyMode::Live, &pepper(1)).unwrap();
        assert!(minted.key.starts_with("lg_live_"));
        assert_eq!(minted.key.len(), 8 + 64);
        assert_eq!(mode_of(&minted.key), Some(KeyMode::Live));
        assert_eq!(minted.hmac, pepper(1).hmac(&minted.key).unwrap());
        assert_ne!(
            minted.hmac,
            pepper(2).hmac(&minted.key).unwrap(),
            "the pepper matters"
        );
        assert!(
            !format!("{minted:?}").contains(&minted.key[8..]),
            "never printed"
        );

        let test = mint(KeyMode::Test, &pepper(1)).unwrap();
        assert_eq!(mode_of(&test.key), Some(KeyMode::Test));
        assert_ne!(test.key[8..], minted.key[8..], "every key is new");

        for not_a_key in ["", "lg_live_", "lg_live_ABC", "Bearer x", "eyJhbGciOi.x.y"] {
            assert_eq!(mode_of(not_a_key), None, "{not_a_key}");
        }
        assert_eq!(
            mode_of(&format!("lg_live_{}", "A".repeat(64))),
            None,
            "lowercase hex only"
        );

        assert_eq!(
            Pepper::new(1, vec![0; 31]).unwrap_err(),
            KeyError::BadPepper
        );
        assert_eq!(
            Pepper::new(0, vec![0; 32]).unwrap_err(),
            KeyError::BadPepper
        );
        assert!(
            !format!("{:?}", pepper(7)).contains('7'),
            "the secret never prints"
        );
        assert!(account_hint().unwrap().starts_with("lg-"));
    }
}
