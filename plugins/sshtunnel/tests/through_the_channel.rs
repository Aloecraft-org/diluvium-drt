//! The plugin as a program: started by the host's side of the channel from
//! the manifest it printed, and asked what it can answer with no
//! service.
//!
//! ## surface block
//!
//! - Entry points: the tests. They drive the host's own
//!   [`PluginConnector`] as the dispatcher does, so they need no `drt`.
//! - Configurable values: none.
//! - Fan-out: none.
//!
//! CI and `script/plugin-smoke.sh` run the binary `cargo test` leaves in
//! `target/`, and cargo builds a crate's binary for its tests only when it
//! has a file here.

#![cfg(any(unix, windows))]

use std::process::Command;

use drt_caps::Scope;
use drt_connector::{CallResult, Connector};
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;
use drt_plugin::plugin::MANIFEST_FLAG;

fn plugin() -> PluginConnector {
    let printed = Command::new(env!("CARGO_BIN_EXE_drt-plugin-sshtunnel"))
        .arg(MANIFEST_FLAG)
        .output()
        .expect("the plugin runs");
    assert!(printed.status.success());
    let manifest = Manifest::parse(&printed.stdout).expect("the host reads it");
    PluginConnector::new("sshtunnel", manifest).expect("a node manifest is served")
}

fn value(json: serde_json::Value) -> rmpv::Value {
    rmpv::ext::to_value(json).unwrap()
}

fn call(c: &PluginConnector, name: &str, args: serde_json::Value, scope: &Scope) -> CallResult {
    pollster::block_on(c.call(name, Some(value(args)), Some(scope)))
}

#[test]
fn it_starts_with_no_tunnel_and_publishes_only_its_scopes_ports() {
    let c = plugin();
    let scope = Scope(value(serde_json::json!({ "ports": [8080] })));
    let list = || call(&c, "sshtunnel/list", serde_json::json!({}), &scope).unwrap();
    assert_eq!(list(), rmpv::Value::Array(vec![]));
    let e = call(
        &c,
        "sshtunnel/open",
        serde_json::json!({ "port": 22, "service": "pinggy" }),
        &scope,
    )
    .unwrap_err();
    assert!(e.detail.contains("port 22 is not in"), "{}", e.detail);
    assert_eq!(list(), rmpv::Value::Array(vec![]));
}

#[test]
fn a_scope_with_no_ports_is_the_calls_error() {
    let c = plugin();
    let scope = Scope(value(serde_json::json!({ "max_open": 1 })));
    let e = call(&c, "sshtunnel/list", serde_json::json!({}), &scope).unwrap_err();
    assert!(e.detail.contains("`ports` is missing"), "{}", e.detail);
}
