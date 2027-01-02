//! A grant's scope narrows the wiring for one instance (issue 172). The
//! wiring is `box`; an instance whose fs grant is scoped to `in` sees the
//! same names its parent does, and only the ones under `in`.

use drt_caps::{CapSet, Grant, Scope};
use drt_connector::{Connector, Dispatcher, Registry};
use drt_connector_fs::FsConnector;
use drt_hostcall::{to_bytes, Request, Status};
use std::sync::Arc;

fn wiring(dir: &std::path::Path, access: &str) -> Scope {
    Scope(rmpv::Value::Map(vec![
        ("scope".into(), dir.to_str().unwrap().into()),
        ("access".into(), access.into()),
    ]))
}

fn limit(path: &str, access: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![
        ("scope".into(), path.into()),
        ("access".into(), access.into()),
    ])
}

fn tree(access: &str) -> (tempfile::TempDir, Dispatcher, FsConnector, Scope) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("in/deep")).unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    std::fs::write(dir.path().join("in/f.txt"), "inside").unwrap();
    std::fs::write(dir.path().join("out/s.txt"), "secret").unwrap();
    let sc = wiring(dir.path(), access);
    let mut registry = Registry::new();
    registry
        .wire("fs", Arc::new(FsConnector::new()), Some(sc.clone()))
        .unwrap();
    (dir, Dispatcher::new(registry), FsConnector::new(), sc)
}

fn call(d: &Dispatcher, caps: &CapSet, name: &str, path: &str) -> Status {
    let mut args = vec![("path".into(), path.into())];
    if name == "fs/write" {
        args.push(("data".into(), "x".into()));
    }
    let raw = to_bytes(&Request {
        tok: 1,
        call: name.into(),
        args: Some(rmpv::Value::Map(args)),
    })
    .unwrap();
    pollster::block_on(d.dispatch(caps, &raw)).status
}

#[test]
fn a_scoped_grant_reaches_its_place_and_nothing_else() {
    let (_dir, d, _, _) = tree("readwrite");
    let caps = CapSet::root(vec![Grant::grant("host:fs/*").with_scope("in".into())]);
    assert_eq!(call(&d, &caps, "fs/read", "in/f.txt"), Status::Ok);
    assert_eq!(call(&d, &caps, "fs/read", "out/s.txt"), Status::Denied);
    assert_eq!(
        call(&d, &caps, "fs/read", "in/../out/s.txt"),
        Status::Denied
    );
    // Read-only by default, whatever the wiring allows.
    assert_eq!(call(&d, &caps, "fs/write", "in/new.txt"), Status::Denied);

    let rw = CapSet::root(vec![
        Grant::grant("host:fs/*").with_scope(limit("in", "readwrite"))
    ]);
    assert_eq!(call(&d, &rw, "fs/write", "in/new.txt"), Status::Ok);
    assert_eq!(call(&d, &rw, "fs/write", "out/new.txt"), Status::Denied);

    // An unscoped grant beside it holds the whole wiring.
    let both = CapSet::root(vec![
        Grant::grant("host:fs/read").with_scope("in".into()),
        Grant::grant("host:fs/*"),
    ]);
    assert_eq!(call(&d, &both, "fs/read", "out/s.txt"), Status::Ok);
}

#[test]
fn a_child_scope_fits_only_inside_its_parents() {
    let (_dir, _, fs, sc) = tree("read");
    let n = |parent: Option<rmpv::Value>, child: rmpv::Value| {
        fs.narrows(
            "host:fs/read",
            Some(&sc),
            parent.map(Scope).as_ref(),
            &Scope(child),
        )
    };
    assert_eq!(n(None, "in".into()), Ok(()));
    assert_eq!(n(Some("in".into()), "in/deep".into()), Ok(()));
    assert!(n(Some("in".into()), "out".into()).is_err());
    assert!(n(Some("in".into()), "in/../out".into()).is_err());
    assert!(n(None, "/etc".into()).is_err());
    assert!(n(None, "missing".into()).is_err());
    // More access than the wiring, or than the parent, is refused.
    assert!(n(None, limit("in", "readwrite")).is_err());
    assert!(n(Some(limit("in", "read")), limit("in/deep", "write")).is_err());
}
