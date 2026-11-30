//! The four calls at the connector boundary, answered by
//! `webauthn-authenticator-rs`'s software passkey: an authenticator this
//! crate did not write, playing the browser.
//!
//! # Surface
//!
//! Entry points: the tests.
//!
//! Configurable values: `RP_ID`, `ORIGIN`, `OTHER_ORIGIN`, the relying
//! party every test is wired as and an origin it does not list.
//!
//! Fan-out: none.

use std::sync::Arc;

use drt_caps::Scope;
use drt_connector::Connector;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::Url;

const RP_ID: &str = "example.com";
const ORIGIN: &str = "https://pass.example.com";
const OTHER_ORIGIN: &str = "https://evil.example.net";

// depth: the wiring, the calls, and the authenticator

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (rmpv::Value::from(k), v))
            .collect(),
    )
}

fn scope(extra: Vec<(&str, rmpv::Value)>) -> Scope {
    let mut entries = vec![
        ("rp_id", RP_ID.into()),
        ("origins", rmpv::Value::Array(vec![ORIGIN.into()])),
    ];
    entries.extend(extra);
    Scope(map(entries))
}

fn wired() -> Arc<dyn Connector> {
    drt_plugin_webauthn::wire(Some(&scope(vec![]))).expect("the scope wires")
}

fn call(c: &Arc<dyn Connector>, name: &str, a: rmpv::Value) -> Result<rmpv::Value, String> {
    pollster::block_on(c.call(name, Some(a), None)).map_err(|e| e.to_string())
}

fn get<'a>(v: &'a rmpv::Value, name: &str) -> &'a rmpv::Value {
    v.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .map(|(_, v)| v)
        .unwrap_or(&rmpv::Value::Nil)
}

fn text(v: &rmpv::Value, name: &str) -> String {
    get(v, name).as_str().unwrap_or("").to_string()
}

fn valid(v: &rmpv::Value) -> bool {
    get(v, "valid") == &rmpv::Value::Boolean(true)
}

fn url(origin: &str) -> Url {
    Url::parse(origin).unwrap()
}

/// The page's half of a registration: `navigator.credentials.create`.
fn create(passkey: &mut SoftPasskey, origin: &str, options: &str) -> String {
    let made = passkey
        .do_registration(url(origin), serde_json::from_str(options).unwrap())
        .expect("the authenticator registers");
    serde_json::to_string(&made).unwrap()
}

/// The page's half of a sign-in: `navigator.credentials.get`.
fn sign(passkey: &mut SoftPasskey, origin: &str, options: &str) -> String {
    let signed = passkey
        .do_authentication(url(origin), serde_json::from_str(options).unwrap())
        .expect("the authenticator signs");
    serde_json::to_string(&signed).unwrap()
}

fn finish(c: &Arc<dyn Connector>, name: &str, begun: &rmpv::Value, response: &str) -> rmpv::Value {
    call(
        c,
        name,
        map(vec![
            ("challenge_id", text(begun, "challenge_id").as_str().into()),
            ("response", response.into()),
        ]),
    )
    .expect("a finish answers a verdict")
}

fn register_begin(c: &Arc<dyn Connector>) -> rmpv::Value {
    call(
        c,
        "webauthn/register_begin",
        map(vec![
            ("user_id", "u-17".into()),
            ("user_name", "ada".into()),
        ]),
    )
    .expect("register_begin")
}

/// A registered passkey: the authenticator, and the credential text a
/// program would store.
fn registered(c: &Arc<dyn Connector>) -> (SoftPasskey, String, String) {
    let mut passkey = SoftPasskey::new(true);
    let begun = register_begin(c);
    let response = create(&mut passkey, ORIGIN, &text(&begun, "options"));
    let done = finish(c, "webauthn/register_finish", &begun, &response);
    assert!(valid(&done), "{done}");
    (
        passkey,
        text(&done, "credential_id"),
        text(&done, "credential"),
    )
}

fn assert_begin(c: &Arc<dyn Connector>, credential: &str) -> rmpv::Value {
    call(
        c,
        "webauthn/assert_begin",
        map(vec![(
            "credentials",
            rmpv::Value::Array(vec![credential.into()]),
        )]),
    )
    .expect("assert_begin")
}

#[test]
fn a_passkey_registers_and_then_signs_in() {
    let c = wired();
    let (mut passkey, id, credential) = registered(&c);
    assert!(!id.is_empty());

    let begun = assert_begin(&c, &credential);
    assert_eq!(get(&begun, "expires_in").as_u64(), Some(300));
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    let done = finish(&c, "webauthn/assert_finish", &begun, &response);
    assert!(valid(&done), "{done}");
    assert_eq!(text(&done, "credential_id"), id);
    assert_eq!(get(&done, "user_verified"), &rmpv::Value::Boolean(true));
    assert_eq!(get(&done, "counter").as_u64(), Some(1));

    // The counter moved, so the credential is answered again, and the
    // new text is what the next sign-in is begun with.
    let updated = text(&done, "credential");
    assert_ne!(updated, credential);
    let begun = assert_begin(&c, &updated);
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    let done = finish(&c, "webauthn/assert_finish", &begun, &response);
    assert_eq!(get(&done, "counter").as_u64(), Some(2));
}

/// A bound sign-in, checked the way a third party would: with the public
/// key from the stored credential, the answered evidence, and `p256` and
/// `sha2`, none of which this plugin's checks are made of.
#[test]
fn a_bound_sign_in_signs_the_binding() {
    use p256::ecdsa::signature::Verifier as _;
    use sha2::{Digest, Sha256};

    let c = wired();
    let (mut passkey, _, credential) = registered(&c);
    let binding = "request 41: approve, limit 250";
    let begin = |binding: &str| {
        call(
            &c,
            "webauthn/assert_begin",
            map(vec![
                (
                    "credentials",
                    rmpv::Value::Array(vec![credential.as_str().into()]),
                ),
                ("binding", binding.into()),
            ]),
        )
        .expect("assert_begin")
    };
    let finish_with = |begun: &rmpv::Value, response: &str, binding: &str| {
        call(
            &c,
            "webauthn/assert_finish",
            map(vec![
                ("challenge_id", text(begun, "challenge_id").as_str().into()),
                ("response", response.into()),
                ("binding", binding.into()),
            ]),
        )
        .expect("a finish answers a verdict")
    };

    let begun = begin(binding);
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    let done = finish_with(&begun, &response, binding);
    assert!(valid(&done), "{done}");

    // The challenge the authenticator signed is SHA-256(nonce || binding).
    let nonce = base64url_decode(&text(&done, "nonce"));
    assert_eq!(nonce.len(), 32);
    let client_data = base64url_decode(&text(&done, "client_data_json"));
    let parsed: serde_json::Value = serde_json::from_slice(&client_data).unwrap();
    let mut hash = Sha256::new();
    hash.update(&nonce);
    hash.update(binding.as_bytes());
    assert_eq!(
        parsed["challenge"],
        base64url_encode(&hash.finalize()).as_str()
    );

    // And the signature is the credential's, over the answered bytes.
    let stored: serde_json::Value = serde_json::from_str(&credential).unwrap();
    let key = &stored["cred"]["cred"]["key"]["EC_EC2"];
    let coordinate = |name: &str| base64url_decode(key[name].as_str().unwrap());
    let mut point = vec![4u8];
    point.extend(coordinate("x"));
    point.extend(coordinate("y"));
    let public = p256::ecdsa::VerifyingKey::from_sec1_bytes(&point).unwrap();
    let mut signed = base64url_decode(&text(&done, "authenticator_data"));
    signed.extend(Sha256::digest(&client_data));
    let signature =
        p256::ecdsa::Signature::from_der(&base64url_decode(&text(&done, "signature"))).unwrap();
    public
        .verify(&signed, &signature)
        .expect("the evidence verifies");

    // A finish that names another binding is refused, and so is a
    // response to an unbound challenge offered for a bound one.
    let begun = begin(binding);
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    let other = finish_with(&begun, &response, "request 41: approve, limit 9000");
    assert_eq!(text(&other, "reason"), "binding");

    let unbound = assert_begin(&c, &credential);
    let begun = begin(binding);
    let response = sign(&mut passkey, ORIGIN, &text(&unbound, "options"));
    assert!(!valid(&finish_with(&begun, &response, binding)));

    // Two sign-ins bound to the same text get different challenges.
    let again = begin(binding);
    assert_ne!(text(&begun, "options"), text(&again, "options"));
}

/// Without a binding there is no nonce, and the evidence is still there.
#[test]
fn an_unbound_sign_in_answers_the_evidence_and_no_nonce() {
    let c = wired();
    let (mut passkey, _, credential) = registered(&c);
    let begun = assert_begin(&c, &credential);
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    let done = finish(&c, "webauthn/assert_finish", &begun, &response);
    assert!(valid(&done));
    assert_eq!(get(&done, "nonce"), &rmpv::Value::Nil);
    assert_ne!(text(&done, "signature"), "");
    assert_ne!(text(&done, "authenticator_data"), "");
    assert_ne!(text(&done, "client_data_json"), "");
}

/// One registration and one sign-in under `user_verification`, by an
/// authenticator that verifies its user or one that only feels a touch:
/// whether it enrolled, and what the sign-in said of the user.
fn enrol_and_sign_in(user_verification: Option<&str>, verifies: bool) -> Option<bool> {
    let extra = user_verification
        .map(|word| vec![("user_verification", word.into())])
        .unwrap_or_default();
    let c = drt_plugin_webauthn::wire(Some(&scope(extra))).expect("the scope wires");
    let mut key = SoftPasskey::new(verifies);
    let begun = register_begin(&c);
    let options = text(&begun, "options");
    if let Some(word) = user_verification {
        let asked: serde_json::Value = serde_json::from_str(&options).unwrap();
        assert_eq!(
            asked["publicKey"]["authenticatorSelection"]["userVerification"],
            word
        );
    }
    // An authenticator that cannot do what the options require declines,
    // as a real key does, and nothing reaches the plugin.
    let made = key
        .do_registration(url(ORIGIN), serde_json::from_str(&options).unwrap())
        .ok()?;
    let response = serde_json::to_string(&made).unwrap();
    let done = finish(&c, "webauthn/register_finish", &begun, &response);
    assert!(valid(&done), "{done}");
    let begun = assert_begin(&c, &text(&done, "credential"));
    let response = sign(&mut key, ORIGIN, &text(&begun, "options"));
    let signed = finish(&c, "webauthn/assert_finish", &begun, &response);
    assert!(valid(&signed), "{signed}");
    get(&signed, "user_verified").as_bool()
}

/// The deployment chooses how much an authenticator must know its user.
#[test]
fn user_verification_is_the_scopes_to_relax() {
    // Required, which is also what no word means: a key that cannot
    // verify its user does not enrol.
    assert_eq!(enrol_and_sign_in(None, true), Some(true));
    assert_eq!(enrol_and_sign_in(None, false), None);
    assert_eq!(enrol_and_sign_in(Some("required"), false), None);
    // Preferred and discouraged: it enrols with a touch, and the sign-in
    // says the user was not verified.
    assert_eq!(enrol_and_sign_in(Some("preferred"), false), Some(false));
    assert_eq!(enrol_and_sign_in(Some("discouraged"), false), Some(false));
    // The software key verifies only when it must, so a key that could
    // have verified is seen to enrol and nothing is said of the flag.
    assert!(enrol_and_sign_in(Some("preferred"), true).is_some());
}

/// A credential enrolled with a touch does not sign in where verification
/// is required, and a bound sign-in works for a security key too.
#[test]
fn a_touch_only_credential_meets_a_deployment_that_requires_more() {
    let relaxed = drt_plugin_webauthn::wire(Some(&scope(vec![(
        "user_verification",
        "preferred".into(),
    )])))
    .unwrap();
    let mut key = SoftPasskey::new(false);
    let begun = register_begin(&relaxed);
    let response = create(&mut key, ORIGIN, &text(&begun, "options"));
    let enrolled = finish(&relaxed, "webauthn/register_finish", &begun, &response);
    let credential = text(&enrolled, "credential");

    let bound = call(
        &relaxed,
        "webauthn/assert_begin",
        map(vec![
            (
                "credentials",
                rmpv::Value::Array(vec![credential.as_str().into()]),
            ),
            ("binding", "request 7: deny".into()),
        ]),
    )
    .unwrap();
    let response = sign(&mut key, ORIGIN, &text(&bound, "options"));
    let done = finish(&relaxed, "webauthn/assert_finish", &bound, &response);
    assert!(valid(&done), "{done}");
    assert_eq!(base64url_decode(&text(&done, "nonce")).len(), 32);

    let strict = wired();
    // The key declines the strict options itself. Its answer to the
    // relaxed ones, offered for the strict challenge, is refused here.
    let begun = assert_begin(&strict, &credential);
    let strict_options = serde_json::from_str(&text(&begun, "options")).unwrap();
    assert!(key.do_authentication(url(ORIGIN), strict_options).is_err());
    let again = assert_begin(&relaxed, &credential);
    let response = sign(&mut key, ORIGIN, &text(&again, "options"));
    let refused = finish(&strict, "webauthn/assert_finish", &begun, &response);
    assert!(!valid(&refused), "{refused}");
}

#[test]
fn a_challenge_is_used_once() {
    let c = wired();
    let (mut passkey, _, credential) = registered(&c);
    let begun = assert_begin(&c, &credential);
    let response = sign(&mut passkey, ORIGIN, &text(&begun, "options"));
    assert!(valid(&finish(
        &c,
        "webauthn/assert_finish",
        &begun,
        &response
    )));
    let again = finish(&c, "webauthn/assert_finish", &begun, &response);
    assert!(!valid(&again));
    assert_eq!(text(&again, "reason"), "challenge");
}

/// A response to one sign-in does not finish another, and a registration's
/// id does not finish a sign-in.
#[test]
fn a_response_answers_only_its_own_challenge() {
    let c = wired();
    let (mut passkey, _, credential) = registered(&c);
    let first = assert_begin(&c, &credential);
    let second = assert_begin(&c, &credential);
    let response = sign(&mut passkey, ORIGIN, &text(&first, "options"));
    let crossed = finish(&c, "webauthn/assert_finish", &second, &response);
    assert!(!valid(&crossed));
    assert_ne!(text(&crossed, "reason"), "");

    let registering = register_begin(&c);
    let wrong_kind = finish(&c, "webauthn/assert_finish", &registering, &response);
    assert_eq!(text(&wrong_kind, "reason"), "challenge");
}

#[test]
fn a_response_from_an_unlisted_origin_is_refused() {
    let c = wired();
    let mut passkey = SoftPasskey::new(true);
    let begun = register_begin(&c);
    // The authenticator itself refuses an origin outside the rp_id, as a
    // browser does, so the page's answer is made for the listed origin
    // and its clientDataJSON is rewritten to name the other one.
    let response = create(&mut passkey, ORIGIN, &text(&begun, "options"));
    let mut doc: serde_json::Value = serde_json::from_str(&response).unwrap();
    let client_data = doc["response"]["clientDataJSON"]
        .as_str()
        .unwrap()
        .to_string();
    let decoded = base64url_decode(&client_data);
    let moved = String::from_utf8(decoded)
        .unwrap()
        .replace(ORIGIN, OTHER_ORIGIN);
    doc["response"]["clientDataJSON"] = base64url_encode(moved.as_bytes()).into();
    let done = finish(&c, "webauthn/register_finish", &begun, &doc.to_string());
    assert!(!valid(&done), "{done}");
}

#[test]
fn another_passkey_does_not_sign_in_as_this_one() {
    let c = wired();
    let (_, _, credential) = registered(&c);
    let (mut other, _, _) = registered(&c);
    let begun = assert_begin(&c, &credential);
    // The other authenticator holds no credential the options allow.
    let refused = other.do_authentication(
        url(ORIGIN),
        serde_json::from_str(&text(&begun, "options")).unwrap(),
    );
    assert!(refused.is_err());
}

/// `exclude` reaches the options, which is where an authenticator that
/// already holds one of the user's passkeys reads it.
#[test]
fn a_registration_excludes_the_passkeys_a_user_has() {
    let c = wired();
    let (_, id, _) = registered(&c);
    let begun = call(
        &c,
        "webauthn/register_begin",
        map(vec![
            ("user_id", "u-17".into()),
            ("user_name", "ada".into()),
            ("exclude", rmpv::Value::Array(vec![id.as_str().into()])),
        ]),
    )
    .unwrap();
    let options: serde_json::Value = serde_json::from_str(&text(&begun, "options")).unwrap();
    assert_eq!(
        options["publicKey"]["excludeCredentials"][0]["id"],
        id.as_str()
    );
}

#[test]
fn a_challenge_expires() {
    let c = drt_plugin_webauthn::wire(Some(&scope(vec![("challenge_ttl", 10.into())]))).unwrap();
    let begun = register_begin(&c);
    assert_eq!(get(&begun, "expires_in").as_u64(), Some(10));
}

#[test]
fn the_scope_is_a_relying_party_or_it_is_refused() {
    let refused = |s: Option<Scope>| match drt_plugin_webauthn::wire(s.as_ref()) {
        Ok(_) => panic!("the scope wired"),
        Err(why) => why,
    };
    assert!(refused(None).contains("{rp_id, origins"));
    assert!(refused(Some(Scope(map(vec![("rp_id", RP_ID.into())])))).contains("origins is a list"));
    assert!(refused(Some(scope(vec![("relay", true.into())]))).contains("does not take 'relay'"));
    assert!(refused(Some(scope(vec![("challenge_ttl", 5.into())]))).contains("10..3600"));
    assert!(
        refused(Some(scope(vec![("user_verification", "optional".into())])))
            .contains("required, preferred or discouraged")
    );
    // An origin that is not under the rp_id, first or later in the list.
    let origins = |list: Vec<&str>| {
        Scope(map(vec![
            ("rp_id", RP_ID.into()),
            (
                "origins",
                rmpv::Value::Array(list.into_iter().map(rmpv::Value::from).collect()),
            ),
        ]))
    };
    assert!(refused(Some(origins(vec![OTHER_ORIGIN]))).contains("refused"));
    assert!(refused(Some(origins(vec![ORIGIN, OTHER_ORIGIN]))).contains("refused"));
}

#[test]
fn arguments_of_the_wrong_shape_are_errors() {
    let c = wired();
    let err = |name: &str, a| call(&c, name, map(a)).unwrap_err();
    assert!(err("webauthn/register_begin", vec![]).contains("args.user_id"));
    assert!(
        err("webauthn/register_begin", vec![("user_id", "u".into())]).contains("args.user_name")
    );
    assert!(err("webauthn/assert_begin", vec![]).contains("args.credentials"));
    assert!(err(
        "webauthn/assert_begin",
        vec![("credentials", rmpv::Value::Array(vec!["{}".into()]))]
    )
    .contains("args.credentials"));
    assert!(err(
        "webauthn/register_finish",
        vec![("response", "not json".into())]
    )
    .contains("args.response does not parse"));
    assert!(err("webauthn/sign", vec![]).contains("no call 'webauthn/sign'"));
}

fn base64url_decode(s: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .unwrap()
}

fn base64url_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}
