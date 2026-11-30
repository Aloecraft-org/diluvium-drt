//! `crypto/scram_credential` and `crypto/scram_verify` at the connector
//! boundary, against RFC 7677 §3's published exchange and against a client
//! written here from RFC 5802 §3 with the `hmac` and `sha2` crates alone.
//!
//! # Surface
//!
//! Entry points: the tests.
//!
//! Configurable values:
//! - `RFC_*`: RFC 7677 §3's exchange (user `user`, password `pencil`).
//! - `ADMIN_PASSWORD`: a password the deployment provisions as a secret.
//! - `ROUNDS`: the iteration count the non-RFC tests use, the floor, so a
//!   debug build stays quick.
//!
//! Fan-out: `scopes`, the two wirings every test runs under: one with a
//! key, and `verify_only` with none.

use base64::Engine as _;
use drt_caps::Scope;
use drt_connector::Connector;
use drt_connector_crypto::CryptoConnector;
use hmac::{Mac, SimpleHmac};
use sha2::{Digest, Sha256};

const RFC_PASSWORD: &str = "pencil";
const RFC_SALT: &str = "W22ZaJ0SNY7soEsUEjb6gQ==";
const RFC_ITERATIONS: i64 = 4096;
const RFC_AUTH_MESSAGE: &str = "n=user,r=rOprNGfwEbeRWgbNEkqO,\
r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096,\
c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0";
const RFC_CLIENT_PROOF: &str = "dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=";
const RFC_SERVER_SIGNATURE: &str = "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=";
const ROUNDS: i64 = 4096;
/// The configured secret `admin-password`, in the keyed wiring only.
const ADMIN_PASSWORD: &str = "correct horse battery staple";

// depth: the scopes, the calls, and a client that shares no code with them

const B64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (rmpv::Value::from(k), v))
            .collect(),
    )
}

fn scopes() -> [Scope; 2] {
    [
        Scope(map(vec![
            ("key", "capability-testing-dev-key-0123456789".into()),
            (
                "secrets",
                rmpv::Value::Array(vec![map(vec![
                    ("name", "admin-password".into()),
                    ("key", ADMIN_PASSWORD.into()),
                ])]),
            ),
        ])),
        Scope(map(vec![("verify_only", true.into())])),
    ]
}

fn call(scope: &Scope, name: &str, a: rmpv::Value) -> Result<rmpv::Value, String> {
    let c = CryptoConnector::new();
    pollster::block_on(c.call(name, Some(a), Some(scope))).map_err(|e| e.to_string())
}

fn text<'a>(v: &'a rmpv::Value, name: &str) -> &'a str {
    v.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .and_then(|(_, v)| v.as_str())
        .unwrap_or("")
}

fn valid(v: &rmpv::Value) -> bool {
    v.as_map()
        .unwrap()
        .iter()
        .any(|(k, v)| k.as_str() == Some("valid") && v == &rmpv::Value::Boolean(true))
}

fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut mac = <SimpleHmac<Sha256> as Mac>::new_from_slice(key).unwrap();
    mac.update(msg);
    mac.finalize().into_bytes().into()
}

/// The client's half, RFC 5802 §3: the proof for `auth_message`, and the
/// server signature the client expects back.
fn client(password: &str, salt_b64: &str, iterations: i64, auth_message: &str) -> (String, String) {
    let salt = B64.decode(salt_b64).unwrap();
    let mut block = salt.clone();
    block.extend_from_slice(&[0, 0, 0, 1]);
    let mut u = hmac(password.as_bytes(), &block);
    let mut salted = u;
    for _ in 1..iterations {
        u = hmac(password.as_bytes(), &u);
        for (s, b) in salted.iter_mut().zip(u) {
            *s ^= b;
        }
    }
    let client_key = hmac(&salted, b"Client Key");
    let stored_key = Sha256::digest(client_key);
    let signature = hmac(&stored_key, auth_message.as_bytes());
    let proof: Vec<u8> = client_key
        .iter()
        .zip(signature)
        .map(|(k, s)| k ^ s)
        .collect();
    let server_key = hmac(&salted, b"Server Key");
    (
        B64.encode(proof),
        B64.encode(hmac(&server_key, auth_message.as_bytes())),
    )
}

fn credential(scope: &Scope, password: &str, salt: Option<&str>, iterations: i64) -> rmpv::Value {
    let mut a = vec![
        ("password", password.into()),
        ("iterations", iterations.into()),
    ];
    if let Some(salt) = salt {
        a.push(("salt", salt.into()));
    }
    call(scope, "crypto/scram_credential", map(a)).expect("scram_credential")
}

fn verify(scope: &Scope, cred: &rmpv::Value, auth_message: &str, proof: &str) -> rmpv::Value {
    call(
        scope,
        "crypto/scram_verify",
        map(vec![
            ("stored_key", text(cred, "stored_key").into()),
            ("server_key", text(cred, "server_key").into()),
            ("auth_message", auth_message.into()),
            ("client_proof", proof.into()),
        ]),
    )
    .expect("scram_verify")
}

/// RFC 7677 §3: the credential made from the published password and salt
/// accepts the published proof and answers the published server signature.
#[test]
fn rfc7677_exchange() {
    for scope in scopes() {
        let cred = credential(&scope, RFC_PASSWORD, Some(RFC_SALT), RFC_ITERATIONS);
        assert_eq!(text(&cred, "salt"), RFC_SALT);
        let v = verify(&scope, &cred, RFC_AUTH_MESSAGE, RFC_CLIENT_PROOF);
        assert!(valid(&v));
        assert_eq!(text(&v, "server_signature"), RFC_SERVER_SIGNATURE);
    }
}

/// A fresh credential has its own random salt, and a client that knows the
/// password proves itself against it.
#[test]
fn a_fresh_credential_accepts_its_password_and_no_other() {
    for scope in scopes() {
        let cred = credential(&scope, "correct horse", None, ROUNDS);
        let other = credential(&scope, "correct horse", None, ROUNDS);
        let salt = text(&cred, "salt");
        assert_eq!(B64.decode(salt).unwrap().len(), 16);
        assert_ne!(salt, text(&other, "salt"));
        assert_ne!(text(&cred, "stored_key"), text(&other, "stored_key"));

        let message = "n=ada,r=abc,r=abcdef,s=c2FsdA==,i=4096,c=biws,r=abcdef";
        let (proof, signature) = client("correct horse", salt, ROUNDS, message);
        let v = verify(&scope, &cred, message, &proof);
        assert!(valid(&v));
        assert_eq!(text(&v, "server_signature"), signature);

        // The wrong password, and the right proof for another exchange.
        let (wrong, _) = client("correct house", salt, ROUNDS, message);
        let v = verify(&scope, &cred, message, &wrong);
        assert!(!valid(&v));
        assert_eq!(
            text(&v, "server_signature"),
            "",
            "a failed login gets no proof"
        );
        let replayed = message.replace("r=abcdef", "r=abcxyz");
        assert!(!valid(&verify(&scope, &cred, &replayed, &proof)));
    }
}

/// With no `iterations`, the default is used and answered, so the caller
/// stores what the client must be told.
#[test]
fn the_default_iterations_are_answered() {
    let scope = &scopes()[0];
    let cred = call(
        scope,
        "crypto/scram_credential",
        map(vec![("password", "pencil".into())]),
    )
    .unwrap();
    let n = cred
        .as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some("iterations"))
        .and_then(|(_, v)| v.as_i64())
        .unwrap();
    assert_eq!(n, 600_000);
}

/// `secret` names a configured secret, and the credential is the one its
/// bytes would give as a password.
#[test]
fn a_configured_secret_stands_in_for_the_password() {
    let [keyed, verify_only] = scopes();
    let named = |scope: &Scope, a: Vec<(&str, rmpv::Value)>| {
        let mut a = a;
        a.push(("iterations", ROUNDS.into()));
        call(scope, "crypto/scram_credential", map(a))
    };
    let cred = named(&keyed, vec![("secret", "admin-password".into())]).unwrap();
    let message = "n=admin,r=abc,r=abcdef,s=c2FsdA==,i=4096,c=biws,r=abcdef";
    let (proof, _) = client(ADMIN_PASSWORD, text(&cred, "salt"), ROUNDS, message);
    assert!(valid(&verify(&keyed, &cred, message, &proof)));

    let unknown = named(&keyed, vec![("secret", "nobody".into())]).unwrap_err();
    assert!(unknown.contains("no configured secret is named 'nobody'"));
    let both = named(
        &keyed,
        vec![
            ("secret", "admin-password".into()),
            ("password", "p".into()),
        ],
    )
    .unwrap_err();
    assert!(both.contains("not both"));
    let keyless = named(&verify_only, vec![("secret", "admin-password".into())]).unwrap_err();
    assert!(keyless.contains("holds no secret"));
}

#[test]
fn arguments_of_the_wrong_shape_are_errors() {
    let scope = &scopes()[0];
    let cred = |a| call(scope, "crypto/scram_credential", map(a)).unwrap_err();
    assert!(cred(vec![]).contains("args.password"));
    assert!(cred(vec![("password", "".into())]).contains("args.password"));
    assert!(
        cred(vec![("password", "p".into()), ("iterations", 4095.into())])
            .contains("args.iterations must be 4096..2000000")
    );
    assert!(
        cred(vec![("password", "p".into()), ("salt", "c2FsdA==".into())])
            .contains("args.salt must be 8..64 bytes")
    );
    assert!(cred(vec![
        ("password", "p".into()),
        ("salt", "not base64!".into())
    ])
    .contains("args.salt"));

    let good = credential(scope, "p", None, ROUNDS);
    let key = text(&good, "stored_key").to_string();
    let verify = |a| call(scope, "crypto/scram_verify", map(a)).unwrap_err();
    assert!(verify(vec![]).contains("args.stored_key must be 32 bytes as base64"));
    assert!(verify(vec![
        ("stored_key", key.as_str().into()),
        ("server_key", "c2hvcnQ=".into()),
    ])
    .contains("args.server_key"));
    assert!(verify(vec![
        ("stored_key", key.as_str().into()),
        ("server_key", key.as_str().into()),
        ("client_proof", key.as_str().into()),
    ])
    .contains("args.auth_message"));
}
