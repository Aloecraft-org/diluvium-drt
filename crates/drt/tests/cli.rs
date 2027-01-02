//! `drt run` end to end, through the real binary: a config file names the
//! ceiling and wires a connector to a place, a program names a file inside
//! that place, and the answer comes back over the hostcall pump.

use std::path::Path;
use std::process::Command;

fn drt() -> Command {
    Command::new(env!("CARGO_BIN_EXE_drt"))
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

/// A guest that makes one hostcall and prints the reply's status, so the
/// test reads the capability decision rather than inferring it.
const CALLER: &str = r#"
local calls = queue.declare("host/calls", { capacity = 4, exported = true, on_full = "reject" })
local replies = queue.declare("host/replies", { capacity = 4 })
queue.push(calls, { tok = 1, call = "fs/read", args = { path = "note.txt" } })
local _, reply = queue.wait({replies})
print(reply.status .. "|" .. tostring(reply.value or reply.detail))
"#;

#[test]
fn a_config_wires_a_connector_to_a_place_and_the_program_names_a_file_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    write(&work.join("note.txt"), "from the granted directory");
    write(&dir.path().join("prog.dlua"), CALLER);
    write(
        &dir.path().join("drt.json"),
        &format!(
            r#"{{
              "caps": [{{"capability": "host:fs/*"}}],
              "connectors": {{
                "fs": {{"scope": {{"scope": "{}", "access": "read"}}}}
              }}
            }}"#,
            work.to_str().unwrap()
        ),
    );

    let out = drt()
        .arg("run")
        .arg(dir.path().join("prog.dlua"))
        .arg("--config")
        .arg(dir.path().join("drt.json"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("ok|from the granted directory"),
        "the program read its file through the granted scope: {stdout}"
    );
}

#[test]
fn a_ceiling_that_does_not_cover_the_call_denies_it() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    write(&work.join("note.txt"), "unreachable");
    write(&dir.path().join("prog.dlua"), CALLER);
    // fs is wired, but the ceiling grants only time: the connector is there
    // and the call still does not happen.
    write(
        &dir.path().join("drt.json"),
        &format!(
            r#"{{
              "caps": [{{"capability": "host:time"}}],
              "connectors": {{
                "fs": {{"scope": {{"scope": "{}"}}}}
              }}
            }}"#,
            work.to_str().unwrap()
        ),
    );

    let out = drt()
        .arg("run")
        .arg(dir.path().join("prog.dlua"))
        .arg("--config")
        .arg(dir.path().join("drt.json"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("denied|"),
        "outside the ceiling is denied, not read: {stdout}"
    );
}

#[test]
fn an_ill_scoped_config_fails_at_startup_by_name() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("prog.dlua"), "return 1");
    write(
        &dir.path().join("drt.json"),
        r#"{"connectors": {"fs": {"scope": {"scope": "/nonexistent/place"}}}}"#,
    );

    let out = drt()
        .arg("run")
        .arg(dir.path().join("prog.dlua"))
        .arg("--config")
        .arg(dir.path().join("drt.json"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("cannot be resolved"),
        "the refusal names the fix: {stderr}"
    );
}

#[test]
fn a_config_may_name_the_program_and_the_argument_wins() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("from_config.dlua"), "print('config')");
    write(&dir.path().join("from_argv.dlua"), "print('argv')");
    let cfg = dir.path().join("drt.json");
    write(
        &cfg,
        &format!(
            r#"{{"program": {{"path": "{}"}}}}"#,
            dir.path().join("from_config.dlua").to_str().unwrap()
        ),
    );

    // No argument: the config's program runs.
    let out = drt().arg("run").arg("--config").arg(&cfg).output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("config"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // An argument overrides it: it is the more specific thing just typed.
    let out = drt()
        .arg("run")
        .arg(dir.path().join("from_argv.dlua"))
        .arg("--config")
        .arg(&cfg)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("argv"));
}

#[test]
fn no_program_anywhere_says_so() {
    let out = drt().arg("run").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("name a program"));
}

/// The budget escape, and the one thing `drt run` can still say about it.
///
/// A guest catches instruction exhaustion with `pcall` and keeps running --
/// the hook clears itself before raising at this pin, so nothing re-arms
/// it. DRT cannot stop that from here (the enforcement fix is upstream,
/// doc/Ask-0.5.0-Reply.md §1.2), but it must not report success for it:
/// exit 0 would make `drt run` the only place in DRT that hides a budget
/// that stopped being enforced.
#[test]
fn a_program_that_caught_its_budget_and_kept_running_does_not_exit_zero() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("prog.dlua"),
        "pcall(function() local n = 0 while true do n = n + 1 end end)\nprint('kept going')\n",
    );
    write(
        &dir.path().join("drt.json"),
        r#"{"budget": {"instructions": 1000000}}"#,
    );

    let out = drt()
        .arg("run")
        .arg(dir.path().join("prog.dlua"))
        .arg("--config")
        .arg(dir.path().join("drt.json"))
        .output()
        .unwrap();

    // The program really did run past the budget -- this is the escape
    // itself, asserted so the test fails loudly if it is ever closed
    // upstream and this whole case becomes unreachable.
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("kept going"),
        "the guest did not get past the budget; if the upstream hook now \
         re-arms, this test and the branch it covers are both obsolete"
    );
    assert!(!out.status.success(), "exit 0 would hide the escape");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("exhausted its instruction budget"),
        "stderr: {stderr}"
    );
}

/// The other half: a program that stays inside its budget is untouched by
/// the check above.
#[test]
fn a_program_inside_its_budget_still_exits_zero() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("prog.dlua"), "print('fine')\n");
    write(
        &dir.path().join("drt.json"),
        r#"{"budget": {"instructions": 1000000}}"#,
    );

    let out = drt()
        .arg("run")
        .arg(dir.path().join("prog.dlua"))
        .arg("--config")
        .arg(dir.path().join("drt.json"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `drt buildinfo` reports which diluvium is inside it.
///
/// The fact used to live only in `BUILDINFO.txt`, which the release
/// workflow writes by grepping `Cargo.lock` — so a binary someone copied
/// off a machine carried no answer at all, and a package's
/// `requires.diluvium` had nothing in the artifact to check against.
/// `doc/Release.md`'s rule is that the compatibility fact travels with the
/// bytes; a fact in a file beside the bytes does not travel with them.
///
/// A **revision**, deliberately, not a version. The core exposes no version
/// string at runtime, and the distinctions that have mattered between the
/// two projects are revision facts.
#[test]
fn buildinfo_reports_the_embedded_diluvium_revision() {
    let out = drt().arg("buildinfo").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix("diluvium: "))
        .expect("buildinfo names the embedded diluvium");
    assert!(
        line.len() >= 7 && line.chars().all(|c| c.is_ascii_hexdigit()),
        "a git revision, or nothing — never a version-shaped string that \
         cannot be checked: {line:?}"
    );

    // And the same fact in the machine-readable form, since that is what a
    // package manager reads.
    let out = drt().arg("buildinfo").arg("--json").output().unwrap();
    let json = String::from_utf8_lossy(&out.stdout);
    assert!(
        json.contains(&format!("\"diluvium\":\"{line}\"")),
        "the two forms must agree: {json}"
    );
}

/// `drt completions bash` prints a script bash can load, naming the verbs
/// this build carries, and needs no config to do it: a login shell sourcing
/// it must not fail on a broken `--config`.
#[test]
fn completions_print_a_bash_script_that_names_the_verbs() {
    let out = drt()
        .args(["--config", "/nonexistent/drt.json", "completions", "bash"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let script = String::from_utf8_lossy(&out.stdout);
    assert!(
        script.contains("complete -F _drt"),
        "a bash completion: {script}"
    );
    for verb in ["run", "start", "repl", "ps", "buildinfo", "completions"] {
        assert!(script.contains(verb), "names `{verb}`");
    }
}

/// `drt buildinfo` names the release tag it was built as, when it was one.
///
/// Every candidate under a version prints that version, so `version:
/// 0.5.0` could not tell rc1 from rc3 and a box's operator recorded the
/// installed tag in a sidecar file because the binary would not say
/// (discofetch `DRT_ASKS.md` §3). The tag is a build-time fact from the
/// release workflow's environment; this test reads the same environment it
/// was compiled under, so it holds for a tagged build and an untagged one.
#[test]
fn buildinfo_names_the_release_tag_when_built_as_one() {
    let expected = option_env!("DRT_RELEASE_TAG").filter(|t| !t.is_empty());
    let text =
        String::from_utf8_lossy(&drt().arg("buildinfo").output().unwrap().stdout).to_string();
    let json = String::from_utf8_lossy(
        &drt()
            .arg("buildinfo")
            .arg("--json")
            .output()
            .unwrap()
            .stdout,
    )
    .to_string();
    match expected {
        Some(tag) => {
            assert!(text.lines().any(|l| l == format!("tag: {tag}")), "{text}");
            assert!(json.contains(&format!("\"tag\":\"{tag}\"")), "{json}");
        }
        None => {
            assert!(
                !text.lines().any(|l| l.starts_with("tag:")),
                "an untagged build names no tag: {text}"
            );
            assert!(json.contains("\"tag\":null"), "{json}");
        }
    }
}

/// `drt buildinfo` names its profile by exact feature set, and the sets
/// it knows are the ones `Cargo.toml` declares.
///
/// Two tables have to agree — the `[features]` profiles in the manifest
/// and the `PROFILE_*` constants in `main.rs` — and nothing but this test
/// makes them. It reads the manifest, closes over what each profile turns
/// on, works out which of those features *this* test binary was compiled
/// with (an integration test shares its package's features), and checks
/// the binary reports the profile that set is. A feature added to `full`
/// in the manifest and forgotten in `main.rs` fails here as `custom`; a
/// feature added to the manifest and unknown to this test fails by name.
/// Every name a profile table carries must be probed, in both the places
/// that probe.
///
/// It builds a `Vec<&str>` and compares it for equality against those tables,
/// so a name in a table with no `feature!` line beside it can never appear in
/// the vector and that profile can never match. It does not fail loudly: the
/// build reports `profile: custom`, which reads as "an unusual feature set"
/// rather than as a bug.
///
/// That happened. `turn-client` went into PROFILE_FULL without a probe, and
/// for four commits every full build called itself `custom` -- which made the
/// examples gate skip all fifteen `needs_build: full` examples, including two
/// that were calling verbs which no longer existed. Nothing was red.
///
/// Both halves are scraped from the one source file rather than read as
/// items, because the tables are private and making them `pub` to be tested
/// would widen the crate's surface for a rule that is internal.
#[test]
fn every_profile_name_is_a_feature_the_binary_probes() {
    let read = |what: &str| std::fs::read_to_string(what).unwrap();
    let source = read(concat!(env!("CARGO_MANIFEST_DIR"), "/src/cli.rs"));
    let here = read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/cli.rs"));

    let quoted = |text: &str| -> Vec<String> {
        text.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_string)
            .collect()
    };

    // Line-shaped, so the `"feature!("` written inside this very test is not
    // itself scraped as a probe.
    let probes = |text: &str| -> Vec<String> {
        let mut out: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("feature!(\"") && l.ends_with("\");"))
            .flat_map(&quoted)
            .collect();
        out.sort();
        out
    };

    let probed = probes(&source);
    let mirrored = probes(&here);
    assert!(
        probed.len() > 10,
        "the scrape found {} probes, so it has stopped matching the source",
        probed.len()
    );
    // Two lists of the same names in two crates. `profile_matches_its_manifest`
    // compares what this file thinks was enabled against what the binary
    // reports, so a name in one list and not the other makes that comparison
    // disagree for a reason that has nothing to do with the binary.
    assert_eq!(
        probed, mirrored,
        "src/cli.rs and tests/cli.rs probe different feature sets"
    );

    let mut checked = 0;
    for table in [
        "PROFILE_FULL",
        "PROFILE_SLIM",
        "PROFILE_WASI",
        "PROFILE_WEB",
    ] {
        let head = format!("const {table}: &[&str] = &[");
        let at = source
            .find(&head)
            .unwrap_or_else(|| panic!("{table} is not declared the way this test reads it"));
        let body = &source[at + head.len()..];
        let body = &body[..body.find("];").expect("a terminated table")];
        for name in quoted(body) {
            assert!(
                probed.contains(&name),
                "{table} lists `{name}` and `enabled_features` does not probe it, so no build \
                 can ever report that profile"
            );
            checked += 1;
        }
    }
    assert!(
        checked > 20,
        "only {checked} names checked across five tables"
    );
}

#[test]
fn profile_matches_its_manifest() {
    const PROFILES: [&str; 4] = ["full", "slim", "wasi", "web"];
    const LEAVES: [&str; 34] = [
        "aloelite",
        "cli",
        "connector-aloecrypt",
        "connector-crypto",
        "connector-data",
        "connector-exec",
        "connector-fs",
        "connector-kv",
        "connector-ldap",
        "connector-net",
        "connector-rest",
        "connector-socket",
        "connector-sql",
        "connector-ssh",
        "connector-ssmtp",
        "connector-time",
        "connector-ws",
        "connector-xmpp",
        "listen",
        "netcheck",
        "numeric",
        "p2p",
        // Experimental, in no profile: a build with it reports `custom`.
        "parallel",
        "plugins",
        // A test dependency expressed as a feature: dev-dependencies cannot be
        // optional, and a shipping feature must not carry crates only its tests
        // use. `wireguard` names it for a real runtime reason -- its TURN
        // fallback -- so it is a leaf both callers reach by name.
        "turn-client",
        "relay",
        "runtime",
        "sshd",
        "stun",
        "bridge",
        "tunnel",
        "turn",
        "webrtc",
        "wireguard",
    ];

    // The manifest's `[features]` table, as `name -> entries`.
    let manifest =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let mut table: Vec<(String, Vec<String>)> = Vec::new();
    let mut in_features = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_features = line == "[features]";
            continue;
        }
        if !in_features || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, rest) = line
            .split_once('=')
            .expect("a feature line is `name = [...]`");
        let entries = rest
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|e| e.trim().trim_matches('"').to_string())
            .filter(|e| !e.is_empty())
            .collect();
        table.push((name.trim().to_string(), entries));
    }
    for (name, _) in &table {
        let known = name == "default"
            || PROFILES.contains(&name.as_str())
            || LEAVES.contains(&name.as_str());
        assert!(
            known,
            "Cargo.toml declares feature '{name}'; teach this test and main.rs's PROFILE_* \
             tables about it"
        );
    }

    // Everything a profile turns on, transitively, by leaf name: `full`
    // names `slim`, `netcheck` names `stun`, `relay` names `listen`.
    fn close(name: &str, table: &[(String, Vec<String>)], into: &mut Vec<String>) {
        let Some((_, entries)) = table.iter().find(|(n, _)| n == name) else {
            return;
        };
        for e in entries {
            if e.starts_with("dep:") || into.contains(e) {
                continue;
            }
            into.push(e.clone());
            close(e, table, into);
        }
    }
    let leaves_of = |profile: &str| -> Vec<String> {
        let mut all = Vec::new();
        close(profile, &table, &mut all);
        all.retain(|f| LEAVES.contains(&f.as_str()));
        all.sort();
        all
    };

    // Which leaves this binary was compiled with, by the same names.
    let mut enabled: Vec<String> = Vec::new();
    macro_rules! feature {
        ($name:literal) => {
            if cfg!(feature = $name) {
                enabled.push($name.to_string());
            }
        };
    }
    feature!("aloelite");
    feature!("cli");
    feature!("connector-aloecrypt");
    feature!("connector-crypto");
    feature!("connector-data");
    feature!("connector-exec");
    feature!("connector-fs");
    feature!("connector-kv");
    feature!("connector-ldap");
    feature!("connector-net");
    feature!("connector-rest");
    feature!("connector-socket");
    feature!("connector-sql");
    feature!("connector-ssh");
    feature!("connector-ssmtp");
    feature!("connector-time");
    feature!("connector-ws");
    feature!("connector-xmpp");
    feature!("listen");
    feature!("netcheck");
    feature!("numeric");
    feature!("p2p");
    feature!("parallel");
    feature!("plugins");
    feature!("relay");
    feature!("runtime");
    feature!("sshd");
    feature!("stun");
    feature!("bridge");
    feature!("tunnel");
    feature!("turn");
    // `wireguard` names it, so a full build has it and PROFILE_FULL lists
    // it. Omitted here, this list reports eighteen leaves where the manifest
    // closure has nineteen and no profile can ever match.
    feature!("turn-client");
    feature!("webrtc");
    feature!("wireguard");
    enabled.sort();

    let expected = PROFILES
        .into_iter()
        .find(|p| leaves_of(p) == enabled)
        .unwrap_or("custom");

    let out = drt().arg("buildinfo").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let reported = text
        .lines()
        .find_map(|l| l.strip_prefix("profile: "))
        .expect("buildinfo names a profile");
    assert_eq!(
        reported, expected,
        "this binary was built with {enabled:?}, which Cargo.toml says is '{expected}'; \
         buildinfo says '{reported}', so main.rs's PROFILE_* tables and the manifest disagree"
    );
}

/// The core facts `buildinfo` reports agree with the changelog, which
/// agrees with `Cargo.lock`.
///
/// `diluvium_version` is still stated in `cli.rs`: the 0.17.1 core answers
/// `dv_features()` but has no `dv_version()`. A fact a binary states about
/// bytes it did not compile is a fact that can be wrong, and the way this
/// one goes wrong is quiet: someone moves the pin, `buildinfo` keeps saying
/// the version before it, and a package's `requires.diluvium_version` is
/// checked against a pin two moves ago.
///
/// `features` is read off the core now, so here it checks the other
/// direction: that the changelog records what the named profile's core
/// actually carries, which is what a package's `requires.features` is
/// checked against.
///
/// So the chain is closed: `script/changelog.py check` ties the changelog's
/// `diluvium` revision to `Cargo.lock`, and this ties the binary's facts to
/// the changelog. Moving the pin, or a profile's `numeric`, without saying
/// so fails one of the two.
#[test]
fn the_hard_coded_core_facts_agree_with_the_changelog() {
    let changelog =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../CHANGELOG.yaml"))
            .expect("the changelog reads");

    // The newest entry, which is the one the tree is building towards. Its
    // fields are the first of each name after `releases:`.
    let newest = changelog
        .split_once("\nreleases:\n")
        .expect("the changelog has releases")
        .1;
    let field = |name: &str| -> String {
        newest
            .lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{name}: ")))
            .unwrap_or_else(|| panic!("the newest release records {name}"))
            .trim()
            .to_string()
    };

    let text =
        String::from_utf8_lossy(&drt().arg("buildinfo").output().unwrap().stdout).to_string();
    let says = |name: &str| -> String {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}: ")))
            .unwrap_or_else(|| panic!("buildinfo says {name}\n{text}"))
            .to_string()
    };

    assert_eq!(
        says("diluvium_version"),
        field("diluvium_version").trim_matches('"').to_string(),
        "DILUVIUM_VERSION in cli.rs and diluvium_version in CHANGELOG.yaml \
         disagree. If the pin moved, both move; the changelog's revision is \
         already checked against Cargo.lock by `script/changelog.py check`."
    );

    // The revision is stamped from `Cargo.lock` by build.rs, so this is the
    // link that catches a pin moved without the changelog following.
    assert_eq!(
        says("diluvium"),
        field("diluvium"),
        "the pin in Cargo.lock and the revision in CHANGELOG.yaml disagree"
    );

    // `features` is per profile in the changelog, so compare against the
    // profile this binary reports itself as. A `custom` build states none,
    // and has no changelog line to be checked against.
    let profile = says("profile");
    if profile == "custom" {
        // No changelog line to check against, but the core still answers:
        // the unconditional set is in every build that has an engine.
        assert!(
            says("features").starts_with("regex,json,msgpack,snapshot"),
            "a custom build reports its core's features\n{text}"
        );
        return;
    }
    let recorded = newest
        .split_once("\n    features:\n")
        .expect("the newest release records features")
        .1
        .lines()
        .find_map(|l| l.trim().strip_prefix(&format!("{profile}: ")))
        .unwrap_or_else(|| panic!("the newest release records features for `{profile}`"))
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(
        says("features"),
        recorded,
        "the core's dv_features() and features.{profile} in CHANGELOG.yaml \
         disagree: the profile's `numeric` and the changelog have drifted"
    );
}
