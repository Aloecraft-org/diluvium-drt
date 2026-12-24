//! `drt p2p --cloudflare` end to end but for Cloudflare: a match server, a
//! parked `drt`, the plugin process it starts, and a caller that is
//! answered with a URL.
//!
//! ## surface block
//!
//! - Entry points: [`main`], which is two programs. Started with the
//!   plugin dial flag it is a `cloudflare` plugin with no edge behind it;
//!   started any other way it is the test, and runs every row of
//!   [`CHECKS`].
//! - Configurable values: [`ABOUT`]; [`BOUND`], how long a process may
//!   take to say what it is waited on for.
//! - Fan-out: [`CHECKS`]; the `match` in [`NoEdge`]'s `call`.
//!
//! The harness is its own for `plugin_run.rs`'s reason: the binary is also
//! the plugin. The real plugin's own tests are `plugins/cloudflare`'s, and
//! what neither covers is a tunnel over the real edge, which needs
//! outbound UDP 7844.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use drt_caps::{Scope, ScopeType};
use drt_connector::{CallError, CallResult, Connector};
use drt_plugin::plugin::About;
use drt_plugin::served;

const ABOUT: About = About {
    family: "cloudflare",
    takes_scope: true,
    pushes: false,
};

const BOUND: Duration = Duration::from_secs(20);

const CHECKS: &[(&str, fn())] = &[
    ("callers_are_answered_with_one_url", callers_share_a_url),
    ("a_park_that_offers_none_says_so", a_park_offers_none),
    ("a_park_without_the_plugin_does_not_park", no_plugin_wired),
];

fn main() {
    // Any argument but the test runner's own is the host's dial.
    if std::env::args().any(|a| a.starts_with("--drt-plugin")) {
        let wire = |_: Option<&Scope>| Ok(Arc::new(NoEdge::default()) as Arc<dyn Connector>);
        served::run(&ABOUT, wire).unwrap();
        return;
    }
    for (name, check) in CHECKS {
        check();
        println!("test {name} ... ok");
    }
}

// depth: the plugin

#[derive(Default)]
struct NoEdge {
    opened: AtomicU64,
}

/// The scope a park makes when the config wires none: its forward's port.
struct AnyScope;

impl ScopeType for AnyScope {
    fn describe(&self) -> &str {
        "anything"
    }
    fn validate(&self, _: Option<&Scope>) -> Result<(), String> {
        Ok(())
    }
}

#[async_trait::async_trait]
impl Connector for NoEdge {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(AnyScope)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        match call {
            "cloudflare/open" => {
                let n = self.opened.fetch_add(1, Ordering::SeqCst) + 1;
                // The port asked for, and the scope handed over, read back
                // through the URL.
                let port = args.as_ref().map(|a| a["port"].clone()).unwrap();
                let ports = scope.map(|s| s.0["ports"].clone()).unwrap();
                let url = format!("https://t{n}-{port}-of-{}.example", ports[0]);
                Ok(rmpv::Value::Map(vec![
                    ("id".into(), format!("cf-{n}").into()),
                    ("url".into(), url.into()),
                ]))
            }
            "cloudflare/status" => Ok(rmpv::Value::Map(vec![])),
            _ => Err(CallError::new(format!("no call '{call}'"))),
        }
    }
}

// depth: the processes

/// A `drt` left running, killed when dropped.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn drt(home: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_drt"));
    c.current_dir(home).env("HOME", home).stdin(Stdio::null());
    c
}

/// Start `args` and wait until its stderr says `ready`.
fn start(home: &std::path::Path, args: &[&str], ready: &'static str) -> Running {
    let mut child = drt(home)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let err = BufReader::new(child.stderr.take().unwrap());
    let running = Running(child);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = String::new();
        for line in err.lines().map_while(Result::ok) {
            seen.push_str(&line);
            seen.push('\n');
            if line.contains(ready) {
                let _ = tx.send(Ok(()));
            }
        }
        let _ = tx.send(Err(seen));
    });
    match rx.recv_timeout(BOUND) {
        Ok(Ok(())) => running,
        other => panic!("{args:?} never said '{ready}': {other:?}"),
    }
}

/// A match server on a port the test chose, and that port's base URL.
fn server(home: &std::path::Path) -> (Running, String) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    let running = start(home, &["p2p", "--match", &port], "listening on");
    (running, format!("http://127.0.0.1:{port}"))
}

/// A config wiring this binary as the plugin, with no scope of its own.
fn wired(home: &std::path::Path) -> String {
    let exe = std::env::current_exe().unwrap();
    let manifest = serde_json::json!({
        "family": "cloudflare", "transport": "spawn", "exec": exe,
        "wiring": { "takes": "own" },
    });
    let at = home.join("cloudflare.plugin.json");
    std::fs::write(&at, manifest.to_string()).unwrap();
    let config = home.join("pc.json");
    let body = serde_json::json!({ "plugins": { "cloudflare": { "manifest": at } } });
    std::fs::write(&config, body.to_string()).unwrap();
    config.to_str().unwrap().to_string()
}

fn ask(home: &std::path::Path, name: &str) -> Output {
    drt(home)
        .args(["p2p", name, "--cloudflare"])
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\r', "")
}

// depth: the checks

fn callers_share_a_url() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (_server, base) = server(home);
    let name = format!("{base}/v1/pc");
    let config = wired(home);
    #[rustfmt::skip]
    let park = [
        "--config", &config, "p2p", "--park", &name, "--H", "auth=answerer-token",
        "--forward", "127.0.0.1:8080", "--cloudflare",
    ];
    let _park = start(home, &park, "present at");
    for _ in 0..2 {
        let out = ask(home, &name);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "https://t1-8080-of-8080.example\n");
    }
}

fn a_park_offers_none() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let (_server, base) = server(home);
    let name = format!("{base}/v1/pc");
    #[rustfmt::skip]
    let park = [
        "p2p", "--park", &name, "--H", "auth=answerer-token", "--forward", "127.0.0.1:8080",
    ];
    let _park = start(home, &park, "present at");
    let out = ask(home, &name);
    let err = text(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{err}");
    assert!(err.contains("not parked with --cloudflare"), "{err}");
}

fn no_plugin_wired() {
    let home = tempfile::tempdir().unwrap();
    let out = drt(home.path())
        .args(["p2p", "--park", "http://127.0.0.1:9/v1/pc"])
        .args(["--forward", "127.0.0.1:8080", "--cloudflare"])
        .output()
        .unwrap();
    let err = text(&out.stderr);
    assert!(!out.status.success(), "{err}");
    assert!(err.contains("drt-plugin-cloudflare --manifest"), "{err}");
}
