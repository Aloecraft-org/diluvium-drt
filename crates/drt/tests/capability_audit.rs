//! The capability audit: the root program turns it on with one call and
//! reads every hostcall made below it, allowed or refused, off a queue of
//! its own. A spawned instance can never watch, even holding the grant.

use std::process::Command;

const CONFIG: &str = r#"{"program": {"path": "p.dlua"},
 "caps": [{"capability": "lifecycle"}, {"capability": "host:fs/read"},
          {"capability": "host:time"}, {"capability": "host:capabilities/*"}],
 "connectors": {"fs": {"scope": {"scope": "box", "access": "read"}}, "time": {}}}"#;

const PROGRAM: &str = r#"
local audit = queue.declare('audit', {capacity = 64})
print('on', host.call('capabilities/audit', {queue = 'audit', args = true}).queue)
host.call('time')  -- the root's own call: not below it, so not reported

local me = host.ref()
local inbox = queue.lookup('inbox')
local child = host.spawn{caps = {
  {capability = 'host:fs/read', scope = 'in'}, 'host:capabilities/*', 'lifecycle'},
  code = [==[
local inbox = queue.lookup('inbox')
local _, b = queue.wait({inbox})
host.try('fs/read', {path = 'in/f.txt'})
host.try('fs/read', {path = 'out/s.txt'})
host.try('time')
local _, _, why = host.try('capabilities/audit', {queue = 'inbox'})
local g = host.spawn{caps = {'host:fs/read'}, code = [[
  host.try('fs/read', {path = 'in/f.txt'})
]]}
queue.wait({queue.declare('nothing', {capacity = 1})}, 300)
queue.push(endpoint.bind(b.parent, 'parent'), {why = why})
]==]}
child.push({parent = me})
local _, m = queue.wait({inbox}, 5000)
print('child audit try', m and m.why)
while true do
  local from, e = queue.wait({audit}, 300)
  if not from then break end
  print(e.node, e.call, e.verdict, e.stage, e.status, e.args and e.args.path or '-')
end
"#;

#[test]
fn the_root_sees_every_call_below_it_and_nothing_else_can_watch() {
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
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "on\taudit", "{stdout}");
    assert!(lines[1].contains("root program's alone"), "{stdout}");
    let events: Vec<&str> = lines[2..].to_vec();
    let want = [
        "root/2\tfs/read\tallowed\tconnector\tok\tin/f.txt",
        // Granted by name, refused by the connector: outside the scope.
        "root/2\tfs/read\trefused\tconnector\tdenied\tout/s.txt",
        "root/2\ttime\trefused\tgrant\tdenied\t-",
        "root/2\tcapabilities/audit\trefused\tgrant\tdenied\t-",
        // A grandchild is below the root too.
        "root/2/3\tfs/read\tallowed\tconnector\tok\tin/f.txt",
    ];
    for w in want {
        assert!(events.contains(&w), "missing {w:?} in\n{stdout}");
    }
    assert!(
        !events.iter().any(|e| e.starts_with("root\t")),
        "the root's own calls are not reported:\n{stdout}"
    );
}
