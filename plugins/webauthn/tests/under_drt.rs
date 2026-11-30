//! The `webauthn` plugin under a real `drt run`: a program registers a
//! passkey and signs in with it, and the plugin checks both.
//!
//! ## surface block
//!
//! - Entry points: `main`, which is two programs. Started by `drt` it is a
//!   software authenticator served as a second plugin, standing where a
//!   browser stands; started by `cargo test` it runs [`CHECKS`], or says
//!   it skipped them.
//! - Configurable values: [`DRT`], the environment variable naming the
//!   `drt` to run under, without which every check is skipped (a `drt`
//!   built with `plugins`, which `full` carries); [`RP_ID`] and
//!   [`ORIGIN`], the relying party the deployment states; [`PROGRAM`],
//!   what the guest runs, and [`EXPECTED`], what it must print.
//! - Fan-out: [`CHECKS`]; the `match` in [`authenticator`], one arm per
//!   call the stand-in browser answers.
//!
//! # Why a second plugin
//!
//! A ceremony is two calls with a browser between them, and the plugin
//! keeps the challenge in its own process, so both calls and the browser's
//! answer have to happen inside one run. The browser's part is the
//! `passkey` family: `webauthn-authenticator-rs`'s software passkey, which
//! shares no code with the plugin's checks. The plugin under test is the
//! real `drt-plugin-webauthn` binary, wired from the manifest it prints.
//!
//! No libtest harness (`harness = false`): the test binary is also the
//! `passkey` plugin `drt` starts, and libtest's `main` would refuse the
//! dial flag.

use std::path::Path;
use std::process::Command;

use drt_plugin::frame::PluginError;
use drt_plugin::plugin::{About, Answer, Hello, MANIFEST_FLAG};
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;

/// Names the `drt` binary the checks run under. Unset, they are skipped:
/// this crate does not build `drt`.
const DRT: &str = "DRT_TEST_PLUGIN_DRT";

/// What the stand-in browser says about itself.
const PASSKEY_ABOUT: About = About {
    family: "passkey",
    takes_scope: false,
    pushes: false,
};

const RP_ID: &str = "example.com";
const ORIGIN: &str = "https://pass.example.com";

/// What the guest runs: a registration, a sign-in, the same answer
/// offered a second time, a second sign-in with the stored credential
/// the first one changed, and a sign-in bound to a decision.
const PROGRAM: &str = r#"
local function ask(name, args)
    local value, status, detail = host.try(name, args)
    if status ~= "ok" then error(name .. ": " .. tostring(detail)) end
    return value
end

local begun = ask("webauthn/register_begin", { user_id = "u-17", user_name = "ada" })
local made = ask("passkey/create", { options = begun.options })
local reg = ask("webauthn/register_finish", { challenge_id = begun.challenge_id, response = made })
print("registered", reg.valid, #reg.credential_id > 0)

begun = ask("webauthn/assert_begin", { credentials = { reg.credential } })
local signed = ask("passkey/get", { options = begun.options })
local finish = { challenge_id = begun.challenge_id, response = signed }
local first = ask("webauthn/assert_finish", finish)
print("signed in", first.valid, first.credential_id == reg.credential_id, first.counter, first.user_verified)
local again = ask("webauthn/assert_finish", finish)
print("again", again.valid, again.reason)

begun = ask("webauthn/assert_begin", { credentials = { first.credential } })
signed = ask("passkey/get", { options = begun.options })
local second = ask("webauthn/assert_finish", { challenge_id = begun.challenge_id, response = signed })
print("signed in", second.valid, second.counter)

begun = ask("webauthn/assert_begin", { credentials = { second.credential }, binding = "request 41: approve" })
signed = ask("passkey/get", { options = begun.options })
local bound = ask("webauthn/assert_finish", { challenge_id = begun.challenge_id, response = signed, binding = "request 41: approve" })
print("bound", bound.valid, #bound.nonce, #bound.signature > 0)
"#;

const EXPECTED: &str = "\
registered\ttrue\ttrue
signed in\ttrue\ttrue\t1\ttrue
again\tfalse\tchallenge
signed in\ttrue\t2
bound\ttrue\t43\ttrue
";

/// A guest of a deployment whose scope the plugin refuses.
const ASKS_ONCE: &str = r#"
print(host.try("webauthn/register_begin", { user_id = "u-17", user_name = "ada" }))
"#;

/// Every check, by the name it reports under.
const CHECKS: &[(&str, fn())] = &[
    (
        "a_program_registers_a_passkey_and_signs_in",
        a_program_registers_a_passkey_and_signs_in,
    ),
    (
        "an_origin_outside_the_relying_party_is_every_calls_error",
        an_origin_outside_the_relying_party_is_every_calls_error,
    ),
];

fn main() {
    if std::env::args().any(|a| a == drt_plugin::spawn::DIAL_FLAG || a == MANIFEST_FLAG) {
        if let Err(e) = drt_plugin::plugin::run(&PASSKEY_ABOUT, authenticator) {
            eprintln!("the stand-in browser stopped: {e}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::var_os(DRT).is_none() {
        println!("skipped: {DRT} names no drt to run under");
        return;
    }
    for (name, check) in CHECKS {
        check();
        println!("test {name} ... ok");
    }
    println!(
        "\ntest result: ok. {} passed; 0 failed; 0 ignored",
        CHECKS.len()
    );
}

// depth: the stand-in browser

/// The `passkey` family: one software authenticator, answering the two
/// documents a page would hand `navigator.credentials`, as the page at
/// [`ORIGIN`].
fn authenticator(
    _hello: Hello,
) -> Result<impl FnMut(&str, Option<rmpv::Value>) -> Answer, PluginError> {
    let mut passkey = SoftPasskey::new(true);
    let origin = webauthn_rs::prelude::Url::parse(ORIGIN).expect("ORIGIN is a URL");
    Ok(move |target: &str, args: Option<rmpv::Value>| {
        let failed = |why: String| PluginError::failed("authenticator", why);
        let options = args
            .as_ref()
            .and_then(|a| a.as_map())
            .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some("options")))
            .and_then(|(_, v)| v.as_str())
            .ok_or_else(|| failed("args.options must be text".into()))?;
        let answer = match target {
            "passkey/create" => {
                let options = serde_json::from_str(options).map_err(|e| failed(e.to_string()))?;
                let made = passkey
                    .do_registration(origin.clone(), options)
                    .map_err(|e| failed(format!("{e:?}")))?;
                serde_json::to_string(&made)
            }
            "passkey/get" => {
                let options = serde_json::from_str(options).map_err(|e| failed(e.to_string()))?;
                let signed = passkey
                    .do_authentication(origin.clone(), options)
                    .map_err(|e| failed(format!("{e:?}")))?;
                serde_json::to_string(&signed)
            }
            other => {
                return Err(PluginError::declined(
                    "no_such_target",
                    format!("this plugin does not serve '{other}'"),
                ))
            }
        };
        Ok(answer.map_err(|e| failed(e.to_string()))?.into())
    })
}

// depth: the root on disk, and the run

/// The manifest `program` prints about itself, written into `dir`.
fn manifest_of(dir: &Path, family: &str, program: &Path) -> String {
    let printed = Command::new(program)
        .arg(MANIFEST_FLAG)
        .output()
        .expect("the plugin starts");
    assert!(
        printed.status.success(),
        "{family} would not print its manifest: {}",
        String::from_utf8_lossy(&printed.stderr)
    );
    let manifest = format!("{family}.plugin.json");
    std::fs::write(dir.join(&manifest), &printed.stdout).expect("the manifest is written");
    manifest
}

/// `drt run` over a root with both plugins, the `webauthn` one handed
/// `origins`, and what it printed.
fn run(program: &str, origins: &[&str]) -> (bool, String, String) {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), program).expect("the program is written");
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:webauthn/*" }, { "capability": "host:passkey/*" }],
        "plugins": {
            "webauthn": {
                "manifest": manifest_of(
                    dir.path(),
                    "webauthn",
                    Path::new(env!("CARGO_BIN_EXE_drt-plugin-webauthn")),
                ),
                "scope": { "rp_id": RP_ID, "origins": origins },
            },
            "passkey": { "manifest": manifest_of(dir.path(), "passkey", &me) },
        },
    });
    std::fs::write(dir.path().join("deploy.json"), config.to_string())
        .expect("the config is written");
    let out = Command::new(std::env::var_os(DRT).expect("checked in main"))
        .args(["run", "--config", "deploy.json"])
        .current_dir(dir.path())
        .output()
        .expect("drt starts");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

// depth: the checks

fn a_program_registers_a_passkey_and_signs_in() {
    let (ok, stdout, stderr) = run(PROGRAM, &[ORIGIN]);
    assert!(ok, "drt run failed.\nstdout: {stdout}\nstderr: {stderr}");
    assert_eq!(stdout, EXPECTED, "stderr: {stderr}");
}

/// The plugin judges its own scope, in its own process, and a scope it
/// refuses is what every call then answers.
fn an_origin_outside_the_relying_party_is_every_calls_error() {
    let (ok, stdout, stderr) = run(ASKS_ONCE, &["https://evil.example.net"]);
    assert!(ok, "drt run failed.\nstdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("error") && stdout.contains("the webauthn plugin's scope is refused"),
        "stdout: {stdout}\nstderr: {stderr}"
    );
}
