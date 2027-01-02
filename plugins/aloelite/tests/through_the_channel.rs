//! The plugin as a program: started by the host's side of the channel,
//! from the manifest it printed, against a volume file in a temp dir.
//!
//! ## surface block
//!
//! - Entry points: the tests. All but the last drive the host's own
//!   [`PluginConnector`] the way the dispatcher does, so they need no
//!   `drt`. The last runs a guest through a real `drt` and is skipped
//!   unless [`DRT`] names one.
//! - Configurable values: [`DRT`], the environment variable naming a `drt`
//!   built with `plugins` (`full` carries it; no build has an `aloelite`
//!   family of its own, so any such build takes this plugin); [`GUEST`],
//!   what that guest runs, and [`PRINTED`], what it must print.
//! - Fan-out: none.

#![cfg(any(unix, windows))]

use std::path::Path;
use std::process::Command;

use drt_caps::Scope;
use drt_connector::{Asker, CallResult, Caller, Connector};
use drt_platform::aloelite::AloeliteFs;
use drt_platform::fs::Backend;
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;
use drt_plugin::plugin::MANIFEST_FLAG;

/// Names a `drt` with the plugin channel, to run [`GUEST`] through.
const DRT: &str = "DRT_TEST_PLUGIN_DRT";

/// What the guest runs: a volume, a mount, a directory and a file written
/// whole and then in a stream, read back, listed, and verified.
const GUEST: &str = r#"
local vol = host.call("aloelite/create_volume", { name = "notes" })
local m = host.call("aloelite/mount", { volume = vol.id })
host.call("aloelite/create_container", { mount = m, path = "/day" })
host.call("aloelite/create_entry", { mount = m, path = "/day/one.txt", data = "first" })
local fd = host.call("aloelite/open_write", { mount = m, path = "/day/two.txt" }).fd
host.call("aloelite/write", { fd = fd, data = "second, " })
host.call("aloelite/write", { fd = fd, data = "streamed" })
host.call("aloelite/close", { fd = fd })
print("one", host.call("aloelite/read_all", { mount = m, path = "/day/one.txt" }))
print("two", host.call("aloelite/read_all", { mount = m, path = "/day/two.txt" }))
local names = {}
for _, e in ipairs(host.call("aloelite/list", { mount = m, path = "/day" })) do
  names[#names + 1] = e.name
end
table.sort(names)
print("list", table.concat(names, ","))
local _, status, detail = host.try("aloelite/read_all", { mount = m, path = "/nope" })
print("missing", status, (detail:match("^[a-z_]+")))
host.call("aloelite/unmount", { mount = m })
print("done")
"#;

/// What it must print.
const PRINTED: &str = "\
one\tfirst
two\tsecond, streamed
list\tone.txt,two.txt
missing\terror\tnot_found
done
";

/// The manifest the built plugin prints about itself.
fn printed_manifest() -> Vec<u8> {
    let printed = Command::new(env!("CARGO_BIN_EXE_drt-plugin-aloelite"))
        .arg(MANIFEST_FLAG)
        .output()
        .expect("the plugin starts");
    assert!(
        printed.status.success(),
        "the plugin would not print its manifest: {}",
        String::from_utf8_lossy(&printed.stderr)
    );
    printed.stdout
}

/// The host's side of the channel, over the manifest the plugin printed.
fn plugin() -> PluginConnector {
    let manifest = Manifest::parse(&printed_manifest()).expect("the host reads it");
    PluginConnector::new("aloelite", manifest).expect("a node manifest is served")
}

fn scope_of(json: serde_json::Value) -> Scope {
    Scope(rmpv::ext::to_value(json).expect("a scope that is a value"))
}

fn file_scope(file: &Path) -> Scope {
    scope_of(serde_json::json!({ "volume_file": file.to_str().unwrap() }))
}

fn call(c: &dyn Connector, op: &str, args: Vec<(&str, rmpv::Value)>, scope: &Scope) -> CallResult {
    let asker = Asker {
        caller: Caller::Node(3),
        grants: &[],
        unscoped: false,
    };
    let args = rmpv::Value::Map(args.into_iter().map(|(k, v)| (k.into(), v)).collect());
    let target = format!("aloelite/{op}");
    pollster::block_on(c.call_as(&asker, &target, Some(args), Some(scope)))
}

fn get(map: &rmpv::Value, key: &str) -> rmpv::Value {
    map.as_map()
        .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some(key)))
        .map(|(_, v)| v.clone())
        .unwrap_or(rmpv::Value::Nil)
}

/// A volume made and mounted through the plugin, and its mount's id
/// (`mount` answers the id itself, not a record).
fn volume_and_mount(c: &dyn Connector, scope: &Scope, name: &str) -> rmpv::Value {
    let vol = call(c, "create_volume", vec![("name", name.into())], scope).expect("a volume");
    call(c, "mount", vec![("volume", get(&vol, "id"))], scope).expect("a mount")
}

/// The Mount API through the frames: a tree written whole and in a stream,
/// read, listed and packed, then unpacked and read by a second process
/// after the first one is gone.
#[test]
fn a_volume_is_written_and_read_through_the_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let scope = file_scope(&dir.path().join("v.aloe"));
    let c = plugin();
    let m = volume_and_mount(&c, &scope, "notes");

    call(
        &c,
        "create_container",
        vec![("mount", m.clone()), ("path", "/day".into())],
        &scope,
    )
    .expect("a directory");
    call(
        &c,
        "create_entry",
        vec![
            ("mount", m.clone()),
            ("path", "/day/one.txt".into()),
            ("data", "first".into()),
        ],
        &scope,
    )
    .expect("a file");
    let opened = call(
        &c,
        "open_write",
        vec![("mount", m.clone()), ("path", "/day/two.txt".into())],
        &scope,
    )
    .expect("a descriptor");
    let fd = get(&opened, "fd");
    for part in ["second, ", "streamed"] {
        call(
            &c,
            "write",
            vec![("fd", fd.clone()), ("data", part.into())],
            &scope,
        )
        .expect("written");
    }
    call(&c, "close", vec![("fd", fd)], &scope).expect("closed");

    let two = call(
        &c,
        "read_all",
        vec![("mount", m.clone()), ("path", "/day/two.txt".into())],
        &scope,
    )
    .expect("read");
    assert_eq!(two.as_slice(), Some(&b"second, streamed"[..]), "{two:?}");
    let listed = call(
        &c,
        "list",
        vec![("mount", m.clone()), ("path", "/day".into())],
        &scope,
    )
    .expect("listed");
    let mut names: Vec<String> = listed
        .as_array()
        .expect("a list")
        .iter()
        .map(|e| get(e, "name").as_str().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["one.txt", "two.txt"]);
    call(
        &c,
        "pack",
        vec![("mount", m.clone()), ("path", "/day".into())],
        &scope,
    )
    .expect("packed");
    call(&c, "unmount", vec![("mount", m)], &scope).expect("unmounted");
    drop(c);

    let again = plugin();
    let vols = call(&again, "list_volumes", vec![], &scope).expect("volumes");
    let vol = &vols.as_array().expect("a list")[0];
    assert_eq!(get(vol, "name").as_str(), Some("notes"));
    let m = call(&again, "mount", vec![("volume", get(vol, "id"))], &scope).expect("a mount");
    // Packed, `/day` is one entry; unpacked, it is the tree again.
    let packed = call(
        &again,
        "stat",
        vec![("mount", m.clone()), ("path", "/day".into())],
        &scope,
    )
    .expect("stat");
    assert_eq!(get(&packed, "type").as_str(), Some("entry"), "{packed:?}");
    call(
        &again,
        "unpack",
        vec![("mount", m.clone()), ("path", "/day".into())],
        &scope,
    )
    .expect("unpacked");
    let one = call(
        &again,
        "read_all",
        vec![("mount", m), ("path", "/day/one.txt".into())],
        &scope,
    )
    .expect("read by the second process");
    assert_eq!(one.as_slice(), Some(&b"first"[..]));
}

/// The scope's PIN encrypts what this deployment creates and opens it
/// again, without a program ever naming it; a scope without it cannot.
#[test]
fn the_scopes_pin_encrypts_and_opens_without_the_program_holding_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("v.aloe");
    let with_pin = scope_of(serde_json::json!({
        "volume_file": file.to_str().unwrap(), "pin": "1234",
    }));
    let c = plugin();
    let m = volume_and_mount(&c, &with_pin, "secret");
    call(
        &c,
        "create_entry",
        vec![
            ("mount", m.clone()),
            ("path", "/k".into()),
            ("data", "v".into()),
        ],
        &with_pin,
    )
    .expect("written");
    call(&c, "unmount", vec![("mount", m)], &with_pin).expect("unmounted");
    drop(c);

    let without = file_scope(&file);
    let c = plugin();
    let vols = call(&c, "list_volumes", vec![], &without).expect("volumes");
    let id = get(&vols.as_array().expect("a list")[0], "id");
    let refused = call(&c, "mount", vec![("volume", id.clone())], &without).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("volume is encrypted; a pin is required"),
        "{refused}"
    );
    let wrong = call(
        &c,
        "mount",
        vec![("volume", id.clone()), ("pin", "0000".into())],
        &without,
    );
    assert!(wrong.is_err(), "a wrong pin mounted: {wrong:?}");
    drop(c);

    let c = plugin();
    let m =
        call(&c, "mount", vec![("volume", id)], &with_pin).expect("mounted with the scope's pin");
    let v = call(
        &c,
        "read_all",
        vec![("mount", m), ("path", "/k".into())],
        &with_pin,
    )
    .expect("read");
    assert_eq!(v.as_slice(), Some(&b"v"[..]));
}

/// A volume the plugin wrote is one the fs connector's `volume_file`
/// scope mounts: one aloelite, one schema era, in a build.
#[test]
fn the_fs_scope_reads_what_the_plugin_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("v.aloe");
    let scope = file_scope(&file);
    let c = plugin();
    let m = volume_and_mount(&c, &scope, "docs");
    call(
        &c,
        "create_entry",
        vec![
            ("mount", m.clone()),
            ("path", "/hello.txt".into()),
            ("data", "from the plugin".into()),
        ],
        &scope,
    )
    .expect("written");
    call(&c, "unmount", vec![("mount", m)], &scope).expect("unmounted");
    drop(c);

    let fs = AloeliteFs::open(&file, "docs", "/", false).expect("the fs backend mounts it");
    let read = fs.read(Path::new("/hello.txt")).expect("read");
    assert_eq!(read, b"from the plugin");
}

/// What the plugin refuses, it names: an operation the spec does not have,
/// an argument an operation does not take, and an error carries the
/// spec's code first.
#[test]
fn a_refusal_names_the_code_and_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let scope = file_scope(&dir.path().join("v.aloe"));
    let c = plugin();
    let none = call(&c, "nothing", vec![], &scope).unwrap_err().to_string();
    assert!(none.starts_with("usage: "), "{none}");
    assert!(none.contains("nothing"), "{none}");
    let extra = call(&c, "list_volumes", vec![("colour", "red".into())], &scope)
        .unwrap_err()
        .to_string();
    assert!(
        extra.starts_with("usage: ") && extra.contains("colour"),
        "{extra}"
    );
    let m = volume_and_mount(&c, &scope, "v");
    let missing = call(
        &c,
        "read_all",
        vec![("mount", m), ("path", "/nope".into())],
        &scope,
    )
    .unwrap_err()
    .to_string();
    assert!(missing.starts_with("not_found: "), "{missing}");
}

/// A scope the plugin cannot use is refused by name, before any call.
#[test]
fn a_scope_that_will_not_do_is_refused() {
    for (scope, says) in [
        (serde_json::json!({ "volume_file": "" }), "names no file"),
        (
            serde_json::json!({ "volume_file": "v", "colour": 1 }),
            "colour",
        ),
        (
            serde_json::json!({ "volume_file": "v", "pin": { "prompt": "hidden" } }),
            "a plugin has no terminal",
        ),
    ] {
        // A fresh process each: the scope is handed over once, at hello.
        let refused = call(&plugin(), "list_volumes", vec![], &scope_of(scope))
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with("the plugin 'aloelite' refused the scope it was given: "),
            "{refused}"
        );
        assert!(refused.contains(says), "{refused}");
    }
}

/// A guest reaches the plugin through a real `drt`. Skipped unless [`DRT`]
/// names one.
#[test]
fn a_guest_reaches_the_plugin_through_drt() {
    let Ok(drt) = std::env::var(DRT) else {
        println!("skipped: {DRT} names no drt built with plugins");
        return;
    };
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), GUEST).unwrap();
    std::fs::write(dir.path().join("aloelite.plugin.json"), printed_manifest()).unwrap();
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:aloelite/*" }],
        "plugins": { "aloelite": {
            "manifest": "aloelite.plugin.json",
            "scope": { "volume_file": "notes.aloe" },
        } },
    });
    std::fs::write(dir.path().join("deploy.json"), config.to_string()).unwrap();
    let out = Command::new(Path::new(&drt))
        .args(["start", "--config", "deploy.json"])
        .current_dir(dir.path())
        .output()
        .expect("drt starts");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "drt start failed: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        PRINTED,
        "stderr: {stderr}"
    );
    assert!(dir.path().join("notes.aloe").exists());
}
