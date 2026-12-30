//! The fs connector holding places, as a command line grants them: several
//! files and directories, each with an access of its own, and paths the
//! way a person types them. What matters most is the refusal: a path in no
//! place is `denied` and never reported as missing, and that holds through
//! `..`, an absolute path and a symlink.

use drt_caps::Scope;
use drt_connector::{CallError, Connector, Status};
use drt_connector_fs::FsConnector;

/// A scope over `base` with `places` as `(path, access)` and the words a
/// program was handed.
fn places(base: &std::path::Path, places: &[(&str, &str)], typed: &[&str]) -> Scope {
    let text = |s: &str| rmpv::Value::from(s);
    Scope(rmpv::Value::Map(vec![
        (text("base"), text(base.to_str().unwrap())),
        (
            text("places"),
            rmpv::Value::Array(
                places
                    .iter()
                    .map(|(path, access)| {
                        rmpv::Value::Map(vec![
                            (text("path"), text(path)),
                            (text("access"), text(access)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            text("typed"),
            rmpv::Value::Array(typed.iter().map(|w| text(w)).collect()),
        ),
    ]))
}

fn path(path: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![("path".into(), path.into())])
}

fn claim(path: &str, access: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![
        ("path".into(), path.into()),
        ("access".into(), access.into()),
    ])
}

fn write(path: &str, data: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![
        ("path".into(), path.into()),
        ("data".into(), data.into()),
    ])
}

fn call(
    fs: &FsConnector,
    sc: &Scope,
    name: &str,
    args: rmpv::Value,
) -> Result<rmpv::Value, CallError> {
    pollster::block_on(fs.call(name, Some(args), Some(sc)))
}

fn field<'a>(map: &'a rmpv::Value, key: &str) -> Option<&'a rmpv::Value> {
    map.as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

/// A directory with `data/in.txt`, `out/`, and `secret.txt` beside them.
fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    std::fs::create_dir(dir.path().join("out")).unwrap();
    std::fs::write(dir.path().join("data").join("in.txt"), "hello").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
    dir
}

fn denied(result: Result<rmpv::Value, CallError>) -> String {
    let e = result.expect_err("refused");
    assert_eq!(e.status, Status::Denied, "{e}");
    e.detail
}

#[test]
fn a_path_is_read_where_it_was_typed_from_and_as_an_absolute_path() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("./data", "read")], &[]);
    let absolute = dir.path().join("data").join("in.txt");
    for typed in [
        "data/in.txt",
        "./data/in.txt",
        "out/../data/in.txt",
        absolute.to_str().unwrap(),
    ] {
        let got = call(&fs, &sc, "fs/read", path(typed)).unwrap();
        assert_eq!(got.as_slice(), Some(&b"hello"[..]), "{typed}");
    }
    let names = call(&fs, &sc, "fs/list", path("data")).unwrap();
    assert_eq!(names, rmpv::Value::Array(vec!["in.txt".into()]));
}

#[test]
fn a_path_in_no_place_is_denied_whether_or_not_it_is_there() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("data", "readwrite")], &[]);
    for outside in [
        "secret.txt",
        "nothing-here.txt",
        "data/../secret.txt",
        "/etc/hosts",
        ".",
    ] {
        for (verb, args) in [
            ("fs/read", path(outside)),
            ("fs/stat", path(outside)),
            ("fs/list", path(outside)),
            ("fs/remove", path(outside)),
            ("fs/write", write(outside, "x")),
            ("fs/claim", claim(outside, "read")),
        ] {
            let why = denied(call(&fs, &sc, verb, args));
            assert!(
                why.contains("outside what this program was granted"),
                "{verb} {outside}: {why}"
            );
        }
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("secret.txt")).unwrap(),
        "secret"
    );
    // Inside a place, a file that is not there is an error about the file.
    let missing = call(&fs, &sc, "fs/read", path("data/nope.txt")).unwrap_err();
    assert_eq!(missing.status, Status::Error, "{missing}");
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_a_place_is_denied_and_one_into_it_is_followed() {
    let dir = tree();
    let fs = FsConnector::new();
    std::os::unix::fs::symlink(
        dir.path().join("secret.txt"),
        dir.path().join("data").join("leak"),
    )
    .unwrap();
    std::os::unix::fs::symlink(dir.path().join("data"), dir.path().join("alias")).unwrap();
    let sc = places(dir.path(), &[("data", "readwrite")], &[]);
    denied(call(&fs, &sc, "fs/read", path("data/leak")));
    denied(call(&fs, &sc, "fs/write", write("data/leak", "x")));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("secret.txt")).unwrap(),
        "secret"
    );
    let got = call(&fs, &sc, "fs/read", path("alias/in.txt")).unwrap();
    assert_eq!(got.as_slice(), Some(&b"hello"[..]));
}

#[test]
fn each_place_has_its_own_access() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(
        dir.path(),
        &[
            ("data", "read"),
            ("out", "write"),
            ("both.txt", "readwrite"),
        ],
        &[],
    );
    let why = denied(call(&fs, &sc, "fs/write", write("data/new.txt", "x")));
    assert!(why.contains("granted for reading"), "{why}");
    assert!(!dir.path().join("data").join("new.txt").exists());

    call(&fs, &sc, "fs/write", write("out/log.txt", "x")).unwrap();
    let why = denied(call(&fs, &sc, "fs/read", path("out/log.txt")));
    assert!(why.contains("granted for writing"), "{why}");

    // A file place nobody has made yet.
    call(&fs, &sc, "fs/write", write("both.txt", "made")).unwrap();
    let got = call(&fs, &sc, "fs/read", path("both.txt")).unwrap();
    assert_eq!(got.as_slice(), Some(&b"made"[..]));
    call(&fs, &sc, "fs/remove", path("both.txt")).unwrap();
}

#[test]
fn stat_says_what_is_there_and_what_the_grant_allows() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("data", "read"), ("out", "readwrite")], &[]);

    let file = call(&fs, &sc, "fs/stat", path("data/in.txt")).unwrap();
    assert_eq!(field(&file, "exists"), Some(&true.into()));
    assert_eq!(field(&file, "kind"), Some(&"file".into()));
    assert_eq!(field(&file, "size"), Some(&5u64.into()));
    assert_eq!(field(&file, "readable"), Some(&true.into()));
    assert_eq!(field(&file, "writable"), Some(&false.into()));

    let folder = call(&fs, &sc, "fs/stat", path("out")).unwrap();
    assert_eq!(field(&folder, "kind"), Some(&"dir".into()));
    assert_eq!(field(&folder, "writable"), Some(&true.into()));

    let makeable = call(&fs, &sc, "fs/stat", path("out/new.txt")).unwrap();
    assert_eq!(field(&makeable, "exists"), Some(&false.into()));
    assert_eq!(field(&makeable, "writable"), Some(&true.into()));

    let no_folder = call(&fs, &sc, "fs/stat", path("out/deep/new.txt")).unwrap();
    assert_eq!(field(&no_folder, "exists"), Some(&false.into()));
    assert_eq!(field(&no_folder, "writable"), Some(&false.into()));

    let read_only = call(&fs, &sc, "fs/stat", path("data/new.txt")).unwrap();
    assert_eq!(field(&read_only, "writable"), Some(&false.into()));
}

#[test]
fn a_typed_word_becomes_a_place_when_the_program_claims_it() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(
        dir.path(),
        &[],
        &[
            "secret.txt",
            "--out=out/result.txt",
            "-ldata",
            "--name",
            "x",
        ],
    );
    // Typed, and not yet claimed: the program has not said it is a path.
    denied(call(&fs, &sc, "fs/read", path("secret.txt")));

    call(&fs, &sc, "fs/claim", claim("secret.txt", "read")).unwrap();
    let got = call(&fs, &sc, "fs/read", path("secret.txt")).unwrap();
    assert_eq!(got.as_slice(), Some(&b"secret"[..]));
    // Claimed for reading is not claimed for writing.
    denied(call(&fs, &sc, "fs/write", write("secret.txt", "x")));

    // The value stuck to a flag is a typed word too.
    call(&fs, &sc, "fs/claim", claim("out/result.txt", "readwrite")).unwrap();
    call(&fs, &sc, "fs/write", write("out/result.txt", "done")).unwrap();
    call(&fs, &sc, "fs/claim", claim("data", "read")).unwrap();
    call(&fs, &sc, "fs/read", path("data/in.txt")).unwrap();

    // A path nobody typed is not the program's to claim, and neither is a
    // piece of a word.
    for unclaimable in ["/etc/hosts", "out", "result.txt", "name"] {
        denied(call(&fs, &sc, "fs/claim", claim(unclaimable, "read")));
    }

    // A claim lasts as long as the connector, and no longer.
    denied(call(
        &FsConnector::new(),
        &sc,
        "fs/read",
        path("secret.txt"),
    ));
}

#[test]
fn a_claim_on_a_granted_place_needs_no_typed_word() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("data", "read")], &[]);
    call(&fs, &sc, "fs/claim", claim("data/in.txt", "read")).unwrap();
    let why = denied(call(
        &fs,
        &sc,
        "fs/claim",
        claim("data/in.txt", "readwrite"),
    ));
    assert!(why.contains("granted for less"), "{why}");
}

#[test]
fn a_directory_scope_answers_stat_and_claim_about_its_inside() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = Scope(rmpv::Value::from(dir.path().to_str().unwrap()));

    let file = call(&fs, &sc, "fs/stat", path("data/in.txt")).unwrap();
    assert_eq!(field(&file, "kind"), Some(&"file".into()));
    assert_eq!(field(&file, "writable"), Some(&false.into()));
    let missing = call(&fs, &sc, "fs/stat", path("data/nope.txt")).unwrap();
    assert_eq!(field(&missing, "exists"), Some(&false.into()));

    call(&fs, &sc, "fs/claim", claim("data/in.txt", "read")).unwrap();
    denied(call(
        &fs,
        &sc,
        "fs/claim",
        claim("data/in.txt", "readwrite"),
    ));
    for outside in ["../x", "/etc/hosts"] {
        denied(call(&fs, &sc, "fs/stat", path(outside)));
        denied(call(&fs, &sc, "fs/claim", claim(outside, "read")));
    }
}

#[test]
fn an_ill_made_places_scope_is_refused_at_startup_by_name() {
    let dir = tree();
    let wire = |sc: Scope| {
        drt_connector::Registry::new()
            .wire("fs", std::sync::Arc::new(FsConnector::new()), Some(sc))
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    wire(places(dir.path(), &[("data", "read")], &[])).unwrap();
    // A place to write may be made later; a place to read must be there.
    wire(places(dir.path(), &[("later", "write")], &[])).unwrap();
    let e = wire(places(dir.path(), &[("later", "read")], &[])).unwrap_err();
    assert!(e.contains("is not there"), "{e}");
    let e = wire(places(dir.path(), &[("data", "sometimes")], &[])).unwrap_err();
    assert!(e.contains("\"readwrite\""), "{e}");
}

/// Through the dispatcher, which is what a program talks to: the reply for
/// a path in no place carries the status `denied`, the same one a call
/// outside the grants gets, and not `error`.
#[test]
fn the_reply_for_an_ungranted_path_says_denied() {
    use drt_hostcall::{to_bytes, Request};
    let dir = tree();
    let mut registry = drt_connector::Registry::new();
    registry
        .wire(
            "fs",
            std::sync::Arc::new(FsConnector::new()),
            Some(places(dir.path(), &[("data", "read")], &[])),
        )
        .unwrap();
    let dispatcher = drt_connector::Dispatcher::new(registry);
    let caps = drt_caps::CapSet::root(vec![drt_caps::Grant::grant("host:fs/*")]);
    let ask = |tok, path: &str| {
        let raw = to_bytes(&Request {
            tok,
            call: "fs/read".into(),
            args: Some(self::path(path)),
        })
        .unwrap();
        pollster::block_on(dispatcher.dispatch(&caps, &raw))
    };
    assert_eq!(ask(1, "data/in.txt").status, Status::Ok);
    let refused = ask(2, "secret.txt");
    assert_eq!(refused.status, Status::Denied);
    assert_eq!(refused.tok, Some(2));
    assert!(refused
        .detail
        .unwrap()
        .contains("outside what this program"));
    assert_eq!(ask(3, "data/nope.txt").status, Status::Error);
}

fn moved(from: &str, to: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![("from".into(), from.into()), ("to".into(), to.into())])
}

#[test]
fn a_move_needs_writing_at_both_ends() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("data", "read"), ("out", "readwrite")], &[]);
    std::fs::write(dir.path().join("out/a.txt"), "a").unwrap();

    denied(call(
        &fs,
        &sc,
        "fs/move",
        moved("data/in.txt", "out/in.txt"),
    ));
    denied(call(&fs, &sc, "fs/move", moved("out/a.txt", "data/a.txt")));
    denied(call(&fs, &sc, "fs/move", moved("out/a.txt", "a.txt")));
    denied(call(&fs, &sc, "fs/move", moved("secret.txt", "out/s.txt")));
    denied(call(&fs, &sc, "fs/mkdir", path("data/new")));
    denied(call(&fs, &sc, "fs/mkdir", path("new")));

    call(&fs, &sc, "fs/mkdir", path("out/sorted")).unwrap();
    call(&fs, &sc, "fs/move", moved("out/a.txt", "out/sorted/a.txt")).unwrap();
    assert!(dir.path().join("out/sorted/a.txt").exists());
}

#[test]
fn a_place_is_not_moved_out_from_under_its_grant() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(
        dir.path(),
        &[("out", "readwrite"), ("data", "readwrite")],
        &[],
    );
    denied(call(&fs, &sc, "fs/move", moved("out", "data/out")));
    assert!(dir.path().join("out").is_dir());
}

/// Writing through a link makes what it leads to, so one that leads
/// nowhere yet is refused rather than taken as the name it has.
#[cfg(unix)]
#[test]
fn a_link_to_something_not_there_is_not_written_through() {
    let dir = tree();
    let fs = FsConnector::new();
    let sc = places(dir.path(), &[("out", "readwrite")], &[]);
    let unmade = dir.path().join("unmade.txt");
    std::os::unix::fs::symlink(&unmade, dir.path().join("out/link")).unwrap();
    let e = call(&fs, &sc, "fs/write", write("out/link", "x")).unwrap_err();
    assert!(e.detail.contains("a link to something"), "{e}");
    assert!(!unmade.exists());
}
