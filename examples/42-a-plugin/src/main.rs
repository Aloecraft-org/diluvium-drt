//! `greet`: a hostcall family drt does not carry, as a program drt starts.
// example: omits a second call; `plugins/xmpp` is a whole family served this way

use drt_plugin::frame::PluginError;
use drt_plugin::plugin::{self, About};
use serde::Deserialize;

/// What the manifest says: the family, and that a deployment writes it a scope.
const ABOUT: About = About {
    family: "greet",
    takes_scope: true,
    pushes: false,
};

#[derive(Deserialize)]
struct Scope {
    greeting: String,
}

#[derive(Deserialize)]
struct Hello {
    name: String,
}

fn main() -> std::io::Result<()> {
    plugin::run(&ABOUT, |host| {
        // Once, before any call: the scope the deployment wrote. A refusal
        // here is what every later call is answered with.
        let scope: Scope = host
            .scope
            .and_then(|scope| rmpv::ext::from_value(scope).ok())
            .ok_or_else(|| PluginError::declined("scope", "greet wants {greeting = \"...\"}"))?;

        Ok(move |call: &str, args: Option<rmpv::Value>| match call {
            "greet/hello" => {
                let hello: Hello = args
                    .and_then(|args| rmpv::ext::from_value(args).ok())
                    .ok_or_else(|| PluginError::failed("args", "hello wants {name = \"...\"}"))?;
                Ok(format!("{}, {}", scope.greeting, hello.name).into())
            }
            other => Err(PluginError::declined(
                "call",
                format!("greet answers hello, not '{other}'"),
            )),
        })
    })
}
