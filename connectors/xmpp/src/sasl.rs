//! SASL for the client side of one login (RFC 6120 §6): SCRAM-SHA-256,
//! SCRAM-SHA-1 (RFC 5802, RFC 7677) and PLAIN (RFC 4616).
//!
//! ## surface block
//!
//! - [`choose`]: the mechanism to use from what the server offers.
//! - [`Mechanism`]: the three, strongest first; [`Login`] runs one.
//! - Configurable: [`MAX_ITERATIONS`].
//!
//! **No channel binding.** The GS2 header is `n,,`: this client does not
//! bind, and says so, which a server that supports `-PLUS` accepts. TLS is
//! what protects the exchange; PLAIN goes only where the stream is TLS or
//! loopback (the scope's rule, checked before any of this runs).
//!
//! **The server is checked too.** SCRAM's last message proves the server
//! knows the stored key; a `success` without a matching `v=` fails the
//! login, so a server that merely says yes is not believed.

use base64::Engine;
use hmac::{Mac, SimpleHmac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// The most PBKDF2 rounds a server may ask for. A hostile server asking
/// for billions would hold the connection's thread for minutes; real ones
/// ask for 4096 to a few hundred thousand.
pub const MAX_ITERATIONS: u32 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mechanism {
    ScramSha256,
    ScramSha1,
    Plain,
}

impl Mechanism {
    pub fn name(self) -> &'static str {
        match self {
            Mechanism::ScramSha256 => "SCRAM-SHA-256",
            Mechanism::ScramSha1 => "SCRAM-SHA-1",
            Mechanism::Plain => "PLAIN",
        }
    }
}

/// The strongest of the three the server offers, or `None`.
pub fn choose(offered: &[String]) -> Option<Mechanism> {
    [
        Mechanism::ScramSha256,
        Mechanism::ScramSha1,
        Mechanism::Plain,
    ]
    .into_iter()
    .find(|m| offered.iter().any(|o| o == m.name()))
}

/// One login in progress.
pub struct Login {
    mechanism: Mechanism,
    user: String,
    password: String,
    nonce: String,
    /// After the server's first message: the AuthMessage and the server
    /// signature its final message must carry.
    expect: Option<Vec<u8>>,
}

impl Login {
    pub fn new(mechanism: Mechanism, user: &str, password: &str) -> Result<Login, String> {
        let mut raw = [0u8; 18];
        drt_platform::entropy::fill(&mut raw).map_err(|e| format!("sasl nonce: {e}"))?;
        Ok(Login {
            mechanism,
            user: user.to_string(),
            password: password.to_string(),
            nonce: b64(&raw),
            expect: None,
        })
    }

    /// The `<auth>` payload, before base64.
    pub fn first(&self) -> Vec<u8> {
        match self.mechanism {
            Mechanism::Plain => format!("\0{}\0{}", self.user, self.password).into_bytes(),
            _ => format!("n,,{}", self.client_first_bare()).into_bytes(),
        }
    }

    fn client_first_bare(&self) -> String {
        format!("n={},r={}", scram_name(&self.user), self.nonce)
    }

    /// Answer a `<challenge>`.
    pub fn respond(&mut self, challenge: &[u8]) -> Result<Vec<u8>, String> {
        match self.mechanism {
            Mechanism::Plain => Err("the server challenged a PLAIN login".into()),
            Mechanism::ScramSha1 => self.scram::<Sha1>(challenge),
            Mechanism::ScramSha256 => self.scram::<Sha256>(challenge),
        }
    }

    /// Check what `<success>` carried. For SCRAM it must prove the server.
    pub fn finish(&self, success: &[u8]) -> Result<(), String> {
        if self.mechanism == Mechanism::Plain {
            return Ok(());
        }
        let expect = self
            .expect
            .as_ref()
            .ok_or("the server said success before the SCRAM exchange was done")?;
        let text = std::str::from_utf8(success).unwrap_or("");
        let got = attr(text, 'v')
            .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).ok())
            .ok_or("the server's SCRAM success carried no signature")?;
        if &got != expect {
            return Err(
                "the server's SCRAM signature is wrong: it does not know this account's key".into(),
            );
        }
        Ok(())
    }

    fn scram<D>(&mut self, challenge: &[u8]) -> Result<Vec<u8>, String>
    where
        D: Digest + hmac::digest::core_api::BlockSizeUser,
    {
        if self.expect.is_some() {
            return Err("the server sent a second SCRAM challenge".into());
        }
        let server_first = std::str::from_utf8(challenge)
            .map_err(|_| "the server's SCRAM challenge is not UTF-8".to_string())?;
        let nonce = attr(server_first, 'r').ok_or("the SCRAM challenge has no nonce")?;
        if !nonce.starts_with(&self.nonce) || nonce.len() == self.nonce.len() {
            return Err("the SCRAM challenge's nonce does not extend this client's".into());
        }
        let salt = attr(server_first, 's')
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
            .ok_or("the SCRAM challenge has no salt")?;
        let rounds: u32 = attr(server_first, 'i')
            .and_then(|i| i.parse().ok())
            .filter(|i| *i >= 1)
            .ok_or("the SCRAM challenge has no iteration count")?;
        if rounds > MAX_ITERATIONS {
            return Err(format!(
                "the server asks for {rounds} SCRAM rounds; {MAX_ITERATIONS} is the host's bound"
            ));
        }

        let salted = hi::<D>(self.password.as_bytes(), &salt, rounds);
        let client_key = hmac::<D>(&salted, b"Client Key");
        let stored_key = D::digest(&client_key).to_vec();
        let without_proof = format!("c=biws,r={nonce}");
        let auth_message = format!(
            "{},{server_first},{without_proof}",
            self.client_first_bare()
        );
        let signature = hmac::<D>(&stored_key, auth_message.as_bytes());
        let proof: Vec<u8> = client_key
            .iter()
            .zip(signature.iter())
            .map(|(a, b)| a ^ b)
            .collect();
        let server_key = hmac::<D>(&salted, b"Server Key");
        self.expect = Some(hmac::<D>(&server_key, auth_message.as_bytes()));
        Ok(format!("{without_proof},p={}", b64(&proof)).into_bytes())
    }
}

// depth: SCRAM's primitives

fn hmac<D>(key: &[u8], data: &[u8]) -> Vec<u8>
where
    D: Digest + hmac::digest::core_api::BlockSizeUser,
{
    let mut mac = <SimpleHmac<D> as hmac::digest::KeyInit>::new_from_slice(key)
        .expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// RFC 5802's Hi(): PBKDF2 with one block, which is all SCRAM uses.
fn hi<D>(password: &[u8], salt: &[u8], rounds: u32) -> Vec<u8>
where
    D: Digest + hmac::digest::core_api::BlockSizeUser,
{
    let mut first = salt.to_vec();
    first.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac::<D>(password, &first);
    let mut out = u.clone();
    for _ in 1..rounds {
        u = hmac::<D>(password, &u);
        for (o, b) in out.iter_mut().zip(u.iter()) {
            *o ^= b;
        }
    }
    out
}

/// A SCRAM attribute's value: `r=...` in `r=...,s=...,i=...`.
fn attr(message: &str, key: char) -> Option<&str> {
    message.split(',').find_map(|part| {
        let mut chars = part.chars();
        (chars.next() == Some(key) && chars.next() == Some('=')).then(|| &part[2..])
    })
}

/// RFC 5802 §5.1: `=` and `,` in a name are escaped.
fn scram_name(user: &str) -> String {
    user.replace('=', "=3D").replace(',', "=2C")
}

pub fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 5802 §5's worked example, user "user", password "pencil".
    #[test]
    fn scram_sha1_matches_rfc_5802() {
        let mut login = Login::new(Mechanism::ScramSha1, "user", "pencil").unwrap();
        login.nonce = "fyko+d2lbbFgONRv9qkxdawL".into();
        assert_eq!(login.first(), b"n,,n=user,r=fyko+d2lbbFgONRv9qkxdawL");
        let answer = login
            .respond(b"r=fyko+d2lbbFgONRv9qkxdawL3rfcNHYJY1ZVvWVs7j,s=QSXCR+Q6sek8bf92,i=4096")
            .unwrap();
        assert_eq!(
            String::from_utf8(answer).unwrap(),
            "c=biws,r=fyko+d2lbbFgONRv9qkxdawL3rfcNHYJY1ZVvWVs7j,p=v0X8v3Bz2T0CJGbJQyF0X+HI4Ts="
        );
        login.finish(b"v=rmF9pqV8S7suAoZWja4dJRkFsKQ=").unwrap();
        assert!(login.finish(b"v=AAAApqV8S7suAoZWja4dJRkFsKQ=").is_err());
    }

    /// RFC 7677 §3's worked example.
    #[test]
    fn scram_sha256_matches_rfc_7677() {
        let mut login = Login::new(Mechanism::ScramSha256, "user", "pencil").unwrap();
        login.nonce = "rOprNGfwEbeRWgbNEkqO".into();
        let answer = login
            .respond(b"r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096")
            .unwrap();
        assert_eq!(
            String::from_utf8(answer).unwrap(),
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        login
            .finish(b"v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=")
            .unwrap();
    }

    #[test]
    fn a_challenge_that_does_not_extend_the_nonce_is_refused() {
        let mut login = Login::new(Mechanism::ScramSha1, "user", "pencil").unwrap();
        login.nonce = "abc".into();
        assert!(login
            .respond(b"r=xyz123,s=QSXCR+Q6sek8bf92,i=4096")
            .is_err());
        assert!(login
            .respond(b"r=abc123,s=QSXCR+Q6sek8bf92,i=99999999")
            .is_err());
    }

    #[test]
    fn choose_takes_the_strongest_offered() {
        let offered = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            choose(&offered(&["PLAIN", "SCRAM-SHA-1"])),
            Some(Mechanism::ScramSha1)
        );
        assert_eq!(
            choose(&offered(&["SCRAM-SHA-256", "SCRAM-SHA-1", "PLAIN"])),
            Some(Mechanism::ScramSha256)
        );
        assert_eq!(choose(&offered(&["EXTERNAL"])), None);
    }
}
