//! The real `drt-plugin-webauthn` binary, started and called the way `drt`
//! does it: wired from the manifest it prints, over the frames.
//!
//! # Surface
//!
//! Entry points: the tests.
//!
//! Configurable values: `RP_ID`, `ORIGIN`, the relying party the scope
//! states.
//!
//! Fan-out: none.

use std::process::Command;

use drt_caps::Scope;
use drt_connector::Connector;
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;
use drt_plugin::plugin::MANIFEST_FLAG;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;
use webauthn_rs::prelude::Url;

const RP_ID: &str = "example.com";
const ORIGIN: &str = "https://pass.example.com";

// depth: the host's side, and the calls

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (rmpv::Value::from(k), v))
            .collect(),
    )
}

fn scope(origin: &str) -> Scope {
    Scope(map(vec![
        ("rp_id", RP_ID.into()),
        ("origins", rmpv::Value::Array(vec![origin.into()])),
    ]))
}

/// The host's half: the plugin's own manifest, and a connector over it.
fn plugin() -> PluginConnector {
    let printed = Command::new(env!("CARGO_BIN_EXE_drt-plugin-webauthn"))
        .arg(MANIFEST_FLAG)
        .output()
        .expect("the plugin starts");
    assert!(printed.status.success());
    let manifest = Manifest::parse(&printed.stdout).expect("the printed manifest parses");
    PluginConnector::new("webauthn", manifest).expect("the manifest is served")
}

fn call(
    c: &PluginConnector,
    scope: &Scope,
    name: &str,
    a: Vec<(&str, rmpv::Value)>,
) -> Result<rmpv::Value, String> {
    pollster::block_on(c.call(name, Some(map(a)), Some(scope))).map_err(|e| e.to_string())
}

fn text(v: &rmpv::Value, name: &str) -> String {
    v.as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .and_then(|(_, v)| v.as_str())
        .unwrap_or("")
        .to_string()
}

#[test]
fn a_passkey_registers_and_signs_in_through_the_frames() {
    let c = plugin();
    let scope = scope(ORIGIN);
    let origin = Url::parse(ORIGIN).unwrap();
    let mut passkey = SoftPasskey::new(true);

    let begun = call(
        &c,
        &scope,
        "webauthn/register_begin",
        vec![("user_id", "u-17".into()), ("user_name", "ada".into())],
    )
    .expect("register_begin");
    let made = passkey
        .do_registration(
            origin.clone(),
            serde_json::from_str(&text(&begun, "options")).unwrap(),
        )
        .unwrap();
    let registered = call(
        &c,
        &scope,
        "webauthn/register_finish",
        vec![
            ("challenge_id", text(&begun, "challenge_id").as_str().into()),
            (
                "response",
                serde_json::to_string(&made).unwrap().as_str().into(),
            ),
        ],
    )
    .expect("register_finish");
    let credential = text(&registered, "credential");
    assert!(!credential.is_empty(), "{registered}");

    // The second call reaches the process that kept the first one's
    // challenge, which is the whole reason the state can live there.
    let begun = call(
        &c,
        &scope,
        "webauthn/assert_begin",
        vec![(
            "credentials",
            rmpv::Value::Array(vec![credential.as_str().into()]),
        )],
    )
    .expect("assert_begin");
    let signed = passkey
        .do_authentication(
            origin,
            serde_json::from_str(&text(&begun, "options")).unwrap(),
        )
        .unwrap();
    let done = call(
        &c,
        &scope,
        "webauthn/assert_finish",
        vec![
            ("challenge_id", text(&begun, "challenge_id").as_str().into()),
            (
                "response",
                serde_json::to_string(&signed).unwrap().as_str().into(),
            ),
        ],
    )
    .expect("assert_finish");
    assert_eq!(
        text(&done, "credential_id"),
        text(&registered, "credential_id")
    );
}

#[test]
fn a_scope_the_plugin_refuses_is_the_calls_error() {
    let c = plugin();
    let why = call(
        &c,
        &scope("https://evil.example.net"),
        "webauthn/register_begin",
        vec![("user_id", "u-17".into()), ("user_name", "ada".into())],
    )
    .unwrap_err();
    assert!(
        why.contains("the webauthn plugin's scope is refused"),
        "{why}"
    );
}
