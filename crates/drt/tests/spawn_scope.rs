//! Issue 172: a spawn states a scope the way a root config does, the scope
//! must fit inside the parent's, and the child's calls are held to it.
//! The root's fs wiring is `box`, read-only; the program names files
//! inside it, so a child scoped to `in` reads `in/f.txt` and not
//! `out/s.txt`.

use std::process::Command;

const CONFIG: &str = r#"{"program": {"path": "p.dlua"},
 "caps": [{"capability": "lifecycle"}, {"capability": "host:fs/read"}],
 "connectors": {"fs": {"scope": {"scope": "box", "access": "read"}}}}"#;

const PROGRAM: &str = r#"
local me = host.ref()
local inbox = queue.lookup('inbox')
local code = [==[
local inbox = queue.lookup('inbox')
local _, b = queue.wait({inbox})
local _, out = host.try('fs/read', {path = 'out/s.txt'})
local _, inside = host.try('fs/read', {path = 'in/f.txt'})
queue.push(endpoint.bind(b.parent, 'parent'), {got = out .. ' ' .. inside})
]==]
local cases = {
  {'names', {'host:fs/read'}},
  {'scoped', {{capability = 'host:fs/read', scope = 'in'}}},
  {'sibling', {{capability = 'host:fs/read', scope = 'in/../out/..'}}},
  {'more', {{capability = 'host:fs/read', scope = {scope = 'in', access = 'readwrite'}}}},
  {'bad', {{capability = 'host:fs/read', nope = 1}}},
}
for _, case in ipairs(cases) do
  local ok, child = pcall(host.spawn, {code = code, caps = case[2]})
  if not ok then print(case[1], 'refused', tostring(child)) else
    child.push({parent = me})
    local _, m = queue.wait({inbox}, 5000)
    print(case[1], m and m.got)
  end
end
"#;

#[test]
fn a_spawned_child_is_held_to_the_scope_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir_all(d.join("box/in")).unwrap();
    std::fs::create_dir_all(d.join("box/out")).unwrap();
    std::fs::write(d.join("box/in/f.txt"), "inside").unwrap();
    std::fs::write(d.join("box/out/s.txt"), "secret").unwrap();
    std::fs::write(d.join("c.json"), CONFIG).unwrap();
    std::fs::write(d.join("p.dlua"), PROGRAM).unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_drt"))
        .args(["start", "--config", "c.json"])
        .current_dir(d)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Named without a scope: the parent's reach, as before.
    assert_eq!(lines[0], "names\tok ok", "{stdout}");
    // Scoped to `in`: the rest of `box` is denied.
    assert_eq!(lines[1], "scoped\tdenied ok", "{stdout}");
    // `in/../out/..` resolves to `box` itself. The parent holds all of
    // `box`, so it fits: the check is on where a path resolves, not on
    // how it is spelled.
    assert_eq!(lines[2], "sibling\tok ok", "{stdout}");
    // Asking for writes under a read-only wiring is refused at spawn, by name.
    assert!(lines[3].starts_with("more\trefused"), "{stdout}");
    assert!(lines[3].contains("'host:fs/read'"), "{stdout}");
    // A table that is not a grant is malformed, as before.
    assert!(lines[4].contains("malformed caps"), "{stdout}");
}
