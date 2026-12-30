//! An install in one file: what is configured, who may sign in, the alarms and
//! the audit trail. Not the history of values, which belongs in the database's
//! own backup.
//!
//! The file is encrypted and authenticated under a passphrase, and holds the
//! key that device passwords are sealed with, so that it is all a new machine
//! needs. This module is the form of the file and reads no database.

pub mod http;
pub mod store;

use std::collections::BTreeMap;

use argon2::Argon2;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The form of the file. A later one is refused rather than half understood.
pub const FORMAT: u32 = 1;

/// What is backed up, in the order it can be written back in.
pub const TABLES: [&str; 17] = [
    "users",
    "api_tokens",
    "runtimes",
    "connections",
    "connections_import",
    "models",
    "model_attributes",
    "model_rules",
    "model_kpis",
    "model_shifts",
    "destinations",
    "routes",
    "integrations_document",
    "code_tables",
    "alarm_rules",
    "alarms",
    "control_audit",
];

/// What is not, and why.
pub const LEFT_OUT: [(&str, &str); 6] = [
    ("sessions", "everybody signs in again"),
    ("identity_setup", "a restore writes it"),
    ("alarm_pending", "what is being judged at this moment"),
    ("alarm_handled", "what has been judged so far"),
    ("alarm_notices", "messages about to be sent"),
    ("engine_checkpoints", "what the engine is working on"),
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub uns_backup: u32,
    pub made_at: String,
    pub salt: String,
    /// Tells a wrong passphrase from a damaged file.
    pub check: String,
    pub nonce: String,
    pub data: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Contents {
    pub site: String,
    /// What device passwords are sealed with, where there is one.
    pub password_key: Option<String>,
    /// How long readings are kept; `None` is for good.
    pub keep_days: Option<i32>,
    pub tables: BTreeMap<String, Vec<Value>>,
    /// The highest id each table had given out.
    pub sequences: BTreeMap<String, i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unreadable {
    Newer,
    Passphrase,
    Damaged,
}

impl Unreadable {
    pub fn words(&self) -> &'static str {
        match self {
            Unreadable::Newer => {
                "this backup was made by a newer version of the platform; update this one first"
            }
            Unreadable::Passphrase => {
                "the passphrase is wrong, or the start of the file has been changed"
            }
            Unreadable::Damaged => "this backup is damaged or not complete",
        }
    }
}

/// The key that encrypts, and after it what tells that the passphrase is right.
fn derive(passphrase: &str, salt: &[u8]) -> [u8; 64] {
    let mut out = [0u8; 64];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut out)
        .expect("a salt and an output of lengths that are allowed");
    out
}

fn cipher(key: &[u8]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).expect("a key of 32 bytes"))
}

/// What is authenticated beside the contents, so that the header cannot be
/// swapped for another.
fn header(format: u32, made_at: &str) -> String {
    format!("uns backup {format} {made_at}")
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).expect("the system random source");
    out
}

pub fn seal(contents: &Contents, passphrase: &str, made_at: &str) -> File {
    let salt = random::<16>();
    let nonce = random::<NONCE_LEN>();
    let derived = derive(passphrase, &salt);
    let mut data = serde_json::to_vec(contents).expect("maps of strings and values");
    cipher(&derived[..32])
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(header(FORMAT, made_at)),
            &mut data,
        )
        .expect("far below the cipher's limit");
    File {
        uns_backup: FORMAT,
        made_at: made_at.to_string(),
        salt: STANDARD.encode(salt),
        check: STANDARD.encode(&derived[32..]),
        nonce: STANDARD.encode(nonce),
        data: STANDARD.encode(data),
    }
}

pub fn open(file: &File, passphrase: &str) -> Result<Contents, Unreadable> {
    if file.uns_backup > FORMAT {
        return Err(Unreadable::Newer);
    }
    let bytes = |text: &str| STANDARD.decode(text).map_err(|_| Unreadable::Damaged);
    let salt = bytes(&file.salt)?;
    if salt.len() != 16 {
        return Err(Unreadable::Damaged);
    }
    let derived = derive(passphrase, &salt);
    if bytes(&file.check)? != derived[32..] {
        return Err(Unreadable::Passphrase);
    }
    let nonce =
        Nonce::try_assume_unique_for_key(&bytes(&file.nonce)?).map_err(|_| Unreadable::Damaged)?;
    let mut data = bytes(&file.data)?;
    let plain = cipher(&derived[..32])
        .open_in_place(
            nonce,
            Aad::from(header(file.uns_backup, &file.made_at)),
            &mut data,
        )
        .map_err(|_| Unreadable::Damaged)?;
    serde_json::from_slice(plain).map_err(|_| Unreadable::Damaged)
}
