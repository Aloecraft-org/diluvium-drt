//! The `plugins` config key, and every way it is refused.
//!
//! # Surface
//!
//! Entry points: the tests. Each builds a `RootConfig` with a `plugins`
//! block and hands it to `wire_connectors`, which is the one path a
//! deployment reaches a plugin through.
//!
//! Configurable values: none.
//!
//! Fan-out: none.
//!
//! Every refusal here happens **at load**, while an operator is watching,
//! rather than on the first call at 3am. Nothing below starts a process:
//! `PluginConnector` starts its own on first use, so wiring is reading a
//! manifest and deciding whether this host can serve it.

#![cfg(all(feature = "plugins", any(unix, windows)))]

use drt_config::{PluginWiring, RootConfig};

/// A config with one plugin wired under `family`, from `manifest`.
fn config_with(family: &str, manifest: &str) -> RootConfig {
    let mut config = RootConfig::default();
    config.plugins.insert(
        family.to_string(),
        PluginWiring {
            manifest: manifest.to_string(),
            ..Default::default()
        },
    );
    config
}

/// Write a manifest to a temp dir and give back its path.
fn manifest_file(dir: &tempfile::TempDir, name: &str, body: &str) -> String {
    let path = dir.path().join(name);
    std::fs::write(&path, body).expect("the manifest is written");
    path.to_string_lossy().into_owned()
}

fn wire(config: &RootConfig) -> Result<(), String> {
    drt::connectors::wire_connectors(config).map(|_| ())
}

/// The ordinary case: a manifest this host can serve is wired, and
/// nothing is started doing it.
#[test]
fn a_plugin_is_wired_from_its_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "greet.plugin.json",
        &format!(r#"{{"family":"greet","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    wire(&config_with("greet", &file)).expect("a wired plugin");
}

/// Whether a deployment may write a scope is the manifest's to say. A
/// plugin that takes none is refused one at load, by family, rather than
/// having it dropped; one that takes its own is wired with whatever shape
/// the deployment wrote, which the plugin checks when it starts.
#[test]
fn a_scope_is_wired_only_for_a_plugin_that_takes_one() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let scope = drt_caps::Scope(rmpv::Value::Map(vec![(
        "interfaces".into(),
        rmpv::Value::Array(vec!["can0".into()]),
    )]));

    let plain = manifest_file(
        &dir,
        "plain.plugin.json",
        &format!(r#"{{"family":"plain","transport":"spawn","exec":"{exec}"}}"#),
    );
    let mut config = config_with("plain", &plain);
    config.plugins.get_mut("plain").unwrap().scope = Some(scope.clone());
    let refusal = wire(&config).expect_err("a scope nobody takes");
    assert!(
        refusal.contains("host:plain") && refusal.contains("takes no scope"),
        "{refusal}"
    );

    let scoped = manifest_file(
        &dir,
        "scoped.plugin.json",
        &format!(
            r#"{{"family":"scoped","transport":"spawn","exec":"{exec}","wiring":{{"takes":"own"}}}}"#
        ),
    );
    let mut config = config_with("scoped", &scoped);
    config.plugins.get_mut("scoped").unwrap().scope = Some(scope);
    wire(&config).expect("a scope for a plugin that takes one");
}

/// A plugin may not take a family this build carries. A guest calling
/// `fs/read` would be answered by a subprocess with the builtin compiled
/// in beside it. `fs` is in every profile, so this holds on every build.
#[test]
fn a_plugin_may_not_shadow_a_family_this_build_carries() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "fs.plugin.json",
        &format!(r#"{{"family":"fs","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    let err = wire(&config_with("fs", &file)).unwrap_err();
    assert!(err.contains("which this build carries itself"), "{err}");
    assert!(err.contains("fs"), "{err}");
}

/// A builtin family this build was compiled without may be answered by a
/// plugin, and one it was compiled with may not, family by family. On a
/// `full` build every row is the refusal; a build without `sql` or
/// `xmpp` (`slim` plus `plugins`) wires those two.
#[test]
fn a_plugin_may_answer_a_builtin_family_only_where_the_build_lacks_it() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    for family in ["time", "sql", "exec", "socket", "crypto", "xmpp"] {
        let file = manifest_file(
            &dir,
            &format!("{family}.plugin.json"),
            &format!(
                r#"{{"family":"{family}","transport":"spawn","scope":"root","exec":"{exec}"}}"#
            ),
        );
        let carried = drt::connectors::builtin(family)
            .expect("a builtin family")
            .carried();
        match wire(&config_with(family, &file)) {
            Err(err) if carried => assert!(
                err.contains("which this build carries itself"),
                "'{family}' was refused for another reason: {err}"
            ),
            Ok(_) if !carried => {}
            Err(err) => panic!("'{family}' is not carried here and was refused: {err}"),
            Ok(_) => panic!("'{family}' is carried here and a plugin took it"),
        }
    }
}

/// One family is served by one thing. A config naming both is a mistake
/// worth saying rather than a precedence rule worth learning.
#[test]
fn a_family_wired_as_both_a_connector_and_a_plugin_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "greet.plugin.json",
        &format!(r#"{{"family":"greet","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    let mut config = config_with("greet", &file);
    config.connectors.insert("greet".into(), Default::default());
    let err = wire(&config).unwrap_err();
    assert!(err.contains("one family is served by one"), "{err}");
}

/// A manifest that is not there is named, with the path the operator
/// wrote, because that is the one thing they can fix.
#[test]
fn a_manifest_that_is_not_there_is_refused_by_its_path() {
    let err = wire(&config_with("greet", "/no/such/greet.plugin.json")).unwrap_err();
    assert!(err.contains("/no/such/greet.plugin.json"), "{err}");
    assert!(err.contains("cannot be read"), "{err}");
}

/// A manifest that is not a manifest is refused where it is read, not
/// where it is first used.
#[test]
fn a_manifest_this_host_cannot_read_is_refused_at_load() {
    let dir = tempfile::tempdir().unwrap();
    let file = manifest_file(&dir, "greet.plugin.json", "this is not json");
    let err = wire(&config_with("greet", &file)).unwrap_err();
    assert!(err.contains("cannot read"), "{err}");
}

/// The config key is the operator's name for the family and the manifest
/// carries the publisher's. A guest calls the first and the plugin answers
/// the second, so the two disagreeing is a typo and not a rename.
#[test]
fn a_manifest_whose_family_disagrees_with_the_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "greet.plugin.json",
        &format!(r#"{{"family":"hello","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    let err = wire(&config_with("greet", &file)).unwrap_err();
    assert!(err.contains("typo"), "{err}");
    assert!(err.contains("hello"), "{err}");
}

/// A `process` manifest names an absolute path, and the manifest reader
/// says so. Checked here too because this is the path a deployment takes,
/// and a refusal that only the unit tests see is a refusal an operator
/// never gets.
#[test]
fn a_manifest_with_a_relative_exec_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = manifest_file(
        &dir,
        "greet.plugin.json",
        r#"{"family":"greet","transport":"spawn","scope":"root","exec":"plugin-echo"}"#,
    );
    let err = wire(&config_with("greet", &file)).unwrap_err();
    assert!(err.contains("absolute"), "{err}");
}

/// The whole point of the name: `capabilities/list` says a family is a
/// plugin and says which one. This is the only place the difference is
/// visible -- a guest that *calls* `greet/hello` cannot tell it left the
/// process, which is what makes a plugin a connector backing rather than
/// a second protocol (`doc/Plugins.md` §4).
#[test]
fn the_capability_menu_names_the_plugin_behind_a_family() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "greeter.plugin.json",
        &format!(r#"{{"family":"greet","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    let registry =
        drt::connectors::wire_connectors(&config_with("greet", &file)).expect("a wired plugin");
    let dispatcher = drt_connector::Dispatcher::new(registry);

    let raw = drt_hostcall::to_bytes(&drt_hostcall::Request {
        tok: 1,
        call: "capabilities/list".into(),
        args: None,
    })
    .unwrap();
    let caps = drt_caps::CapSet::root(vec![drt_caps::Grant::grant("host:capabilities/list")]);
    let reply = pollster::block_on(dispatcher.dispatch(&caps, &raw));

    let rows = match reply.value.as_ref().expect("the menu answers") {
        rmpv::Value::Array(v) => v.clone(),
        other => panic!("the menu is an array, got {other:?}"),
    };
    let greet = rows
        .iter()
        .find_map(|row| match row {
            rmpv::Value::Map(m) => {
                let field = |k: &str| m.iter().find(|(key, _)| key.as_str() == Some(k));
                match field("name") {
                    Some((_, v)) if v.as_str() == Some("greet") => Some(m.clone()),
                    _ => None,
                }
            }
            _ => None,
        })
        .expect("a 'greet' row in the menu");
    let field = |k: &str| {
        greet
            .iter()
            .find(|(key, _)| key.as_str() == Some(k))
            .map(|(_, v)| v.clone())
            .unwrap_or(rmpv::Value::Nil)
    };

    assert_eq!(field("kind").as_str(), Some("plugin"));
    // The manifest file is `greeter.plugin.json` and the family is
    // `greet`: the owner is the plugin's name, which is why it is not
    // simply the family echoed back.
    assert_eq!(field("owner").as_str(), Some("greeter"));
}

/// A transport this build cannot serve is refused at load, like every
/// other thing the `plugins` block refuses -- not on the first call.
///
/// `tcp` is the case that is unserviceable on every platform: the address
/// is the deployment's to name and no deployment names one yet. The
/// `process`-on-Windows case is the same refusal on one platform, spelled
/// by the same function.
#[test]
fn a_transport_this_build_cannot_serve_is_refused_at_load() {
    let dir = tempfile::tempdir().unwrap();
    let file = manifest_file(
        &dir,
        "far.plugin.json",
        r#"{"family":"far","transport":"tcp","scope":"root"}"#,
    );
    let err = wire(&config_with("far", &file)).unwrap_err();
    assert!(
        err.contains("tcp"),
        "the refusal names the transport: {err}"
    );
    assert!(
        err.contains("address"),
        "and says what is missing about it: {err}"
    );
}

/// Every way the block can be refused, in one table, asserting the one
/// property each individual test above does not: the message names the
/// **family** it is about.
///
/// A deployment wires several plugins. "the manifest cannot be read" is a
/// different message when it says which of the six it means, and a
/// refusal added later that forgets to say so fails here rather than in
/// an operator's terminal.
#[test]
fn every_refusal_names_the_family_it_is_about() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let cases: Vec<(&str, String)> = vec![
        ("gone", "/nonexistent/gone.plugin.json".to_string()),
        (
            "junk",
            manifest_file(&dir, "junk.plugin.json", "{not json at all"),
        ),
        (
            "mismatch",
            manifest_file(
                &dir,
                "mismatch.plugin.json",
                &format!(
                    r#"{{"family":"other","transport":"spawn","scope":"root","exec":"{exec}"}}"#
                ),
            ),
        ),
        (
            "far",
            manifest_file(
                &dir,
                "far.plugin.json",
                r#"{"family":"far","transport":"tcp","scope":"root"}"#,
            ),
        ),
        (
            "rel",
            manifest_file(
                &dir,
                "rel.plugin.json",
                r#"{"family":"rel","transport":"spawn","scope":"root","exec":"plugin-echo"}"#,
            ),
        ),
        (
            "oddscope",
            manifest_file(
                &dir,
                "oddscope.plugin.json",
                &format!(
                    r#"{{"family":"oddscope","transport":"spawn","scope":"per-call","exec":"{exec}"}}"#
                ),
            ),
        ),
    ];

    for (family, manifest) in cases {
        let err = match wire(&config_with(family, &manifest)) {
            Err(e) => e,
            Ok(()) => panic!("'{family}' should be refused and was wired"),
        };
        assert!(
            err.contains(family),
            "the refusal for '{family}' does not name it: {err}"
        );
    }
}

/// A deployment may raise the three limits whose right value depends on
/// the machine rather than on the plugin -- the overrides `doc/Plugins.md`
/// promises, which until now were refused as unknown keys.
///
/// This is what lets an operator run a third-party plugin whose publisher
/// wrote a 30-second ceiling on hardware where the model takes longer to
/// load, without editing a file that shipped with someone else's program.
#[test]
fn a_deployment_raises_the_limits_a_manifest_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "slow.plugin.json",
        &format!(
            r#"{{"family":"slow","transport":"spawn","scope":"root","exec":"{exec}",
                 "max_inflight":2,"call_timeout_ms":30000,"dial_back_timeout_ms":10000}}"#
        ),
    );

    // The manifest's own numbers, with nothing overridden.
    let bytes = std::fs::read(&file).unwrap();
    let plain = drt_plugin::manifest::Manifest::parse(&bytes).unwrap();
    assert_eq!(plain.max_inflight, 2);
    assert_eq!(plain.call_timeout_ms, 30_000);
    assert_eq!(plain.dial_back_timeout_ms, 10_000);

    let raised = plain
        .clone()
        .with_overrides(drt_plugin::manifest::Overrides {
            max_inflight: Some(16),
            call_timeout_ms: Some(300_000),
            dial_back_timeout_ms: Some(120_000),
        })
        .expect("a deployment may raise them");
    assert_eq!(raised.max_inflight, 16);
    assert_eq!(raised.call_timeout_ms, 300_000);
    assert_eq!(
        raised.dial_back_timeout_ms, 120_000,
        "the budget that locked a slow-starting plugin out entirely"
    );

    // Absent means "keep the manifest's", so overriding one leaves the
    // other two exactly as the publisher wrote them.
    let one = plain
        .with_overrides(drt_plugin::manifest::Overrides {
            call_timeout_ms: Some(90_000),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(one.call_timeout_ms, 90_000);
    assert_eq!(one.max_inflight, 2, "untouched");
    assert_eq!(one.dial_back_timeout_ms, 10_000, "untouched");

    // And the whole thing loads through the real config path.
    let mut config = config_with("slow", &file);
    config.plugins.get_mut("slow").unwrap().call_timeout_ms = Some(90_000);
    wire(&config).expect("a config carrying an override loads");
}

/// An operator's zero is refused exactly as a publisher's is, and says the
/// same thing: the key, and what it would mean.
#[test]
fn a_zero_override_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let exec = env!("CARGO_BIN_EXE_drt");
    let file = manifest_file(
        &dir,
        "z.plugin.json",
        &format!(r#"{{"family":"z","transport":"spawn","scope":"root","exec":"{exec}"}}"#),
    );
    let mut config = config_with("z", &file);
    config.plugins.get_mut("z").unwrap().call_timeout_ms = Some(0);

    let err = wire(&config).unwrap_err();
    assert!(
        err.contains("call_timeout_ms"),
        "the refusal names the key: {err}"
    );
    assert!(
        err.contains("never finish a call in time"),
        "and what a zero would mean: {err}"
    );
}
