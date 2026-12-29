# 42-a-plugin

A hostcall family `drt` was not built with. `greet` is a program of its
own, `drt` starts it on the first call, and `app.dlua` cannot tell it from
a builtin.

## Run it

```
cd examples/42-a-plugin
cargo run -q -p drt-plugin-greet -- --manifest > greet.plugin.json
drt run --config app.json
```

The first line builds the plugin, which is `src/main.rs`, and has it write
its own manifest. `./demo.sh` runs both, which is how the gate runs it.

## What you should see

```
  greet/hello ada        ok      hei, ada
  greet/hello, no name   error   args: hello wants {name = "..."}
  greet/shout            error   call: greet answers hello, not 'greet/shout'
  greet/admin            denied  'greet/admin' is outside this instance's grants
  greet                  plugin  owner=greet
  capabilities           builtin owner=nil
```

## What it teaches

**A plugin's `main` is one call.** `plugin::run` obtains the stream `drt`
offered and answers each call with the closure it is given: a name such as
`greet/hello` and its arguments in, a value or an error out.

**The manifest is printed, never written by hand.** It names the family
and the program's own absolute path, so it is right for the machine it was
printed on. That is why it is not in this directory until you run the
first line.

**`plugins` sits beside `connectors`.** The key is the family a program
calls. A plugin may not take the name of a family this build carries: wire
that one under `connectors`.

**The gate is still `drt`'s.** `greet/admin` is not in `caps`, so it is
`denied` before the plugin hears of it. `error` is the plugin's own word,
for a call it accepted and could not answer.

**The scope is handed over before any call.** `{"greeting": "hei"}` is
`app.json`'s, and the plugin accepts it or refuses it. Change the key and
every call answers `the plugin 'greet' refused the scope it was given`.
Unlike a builtin's, the scope is enforced by the plugin and not by `drt`:
it binds a plugin that chose to honour it.

**One process per calling instance**, started on that instance's first
call and gone when it is.

## What it does not show

A plugin that says things unprompted (`pushes`), or a whole connector
served as one: `plugins/xmpp` is both. Plugins are in the `full` build
only, and releases do not carry plugin binaries yet.
