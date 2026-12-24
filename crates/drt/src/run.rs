//! `drt run`: config + one program is a complete deployment (SPEC.md §5).
//!
//! The single-instance drive loop, doing the host-protocol duties of
//! `doc/Host.md` for a population of one: run until parked, pump
//! `host/calls` through the dispatcher into `host/replies` (every drained
//! request answered), honour park timeouts on our clock, and call a park
//! that nothing will ever fire what it is — a deadlock the program can see.
//!
//! The loop itself is [`crate::drive::Solo`]'s; this file is the native
//! host around it — the one that may sleep — and the wording of what a
//! stuck program is told.
//!
//! ## surface block
//!
//! - Entry points: [`run`] and [`run_source`], a program to its exit
//!   status; [`prepare`] and [`prepare_source`], the same program loaded
//!   for a host that ticks it itself; [`settle`], what a tick means for
//!   the run; [`finish`], what the connectors say at teardown;
//!   [`arg_statement`], a command line as the program's `arg`.
//! - Configurable values: [`EXIT_OK`] and [`EXIT_FAILED`].

use std::path::Path;
use std::sync::Arc;

use drt_caps::{CapSet, Grant};
use drt_connector::Dispatcher;
use drt_swarm::engine::{diluvium_engine::DiluviumEngine, LoadSpec, ProgramBytes};

use crate::drive::{Next, Outcome, Solo};

/// Where the budget-escape refusal below sends the reader. A pointer, not a
/// message: the failure needs more explanation than an error line can carry
/// and the explanation is not this file's to hold.
const BUDGET_ESCAPE_DOC: &str = "doc/Ask-0.5.0-Reply.md \u{a7}1.2";

/// The exit status of a run that ended with nothing to say for itself.
pub const EXIT_OK: u8 = 0;

/// The exit status of a run `drt` has a sentence about: the program raised,
/// stuck, escaped its budget, or a connector lost work at teardown. A
/// program that wants another status asks for it (`drive::EXIT`).
pub const EXIT_FAILED: u8 = 1;

/// A program's command line as the statement that defines `arg`, Lua's own
/// shape for it: the words at `1..n` and the program's name at `0`.
///
/// A statement in front of the program rather than a call into the instance,
/// because the instance ABI has queues and no globals: source is the one
/// thing a host hands a program before it runs. It ends without a newline,
/// so the program's own lines keep their numbers in a traceback.
///
/// Every byte outside a short safe set is written as a decimal escape, so no
/// word -- a quote, a newline, a long bracket -- can end the string early.
pub fn arg_statement(script: &str, words: &[String]) -> String {
    fn quoted(out: &mut String, word: &str) {
        out.push('"');
        for byte in word.bytes() {
            if byte.is_ascii_alphanumeric() || b" _-./:=+,@%".contains(&byte) {
                out.push(byte as char);
            } else {
                out.push_str(&format!("\\{byte:03}"));
            }
        }
        out.push('"');
    }
    let mut out = String::from("arg={[0]=");
    quoted(&mut out, script);
    for word in words {
        out.push(',');
        quoted(&mut out, word);
    }
    out.push_str("} ");
    out
}

/// Load the program under the ceiling. Nothing runs until the first tick.
///
/// Through [`crate::modules::program_load`], so a program with modules beside
/// it gets the generated chunk that carries them and a program without one
/// gets its own source under its own name -- the second being every program
/// that existed before modules did.
///
/// `args` is the program's own command line, which it reads as `arg` with
/// the path it was run by at `arg[0]`. `None` defines no `arg` at all and
/// leaves the source untouched: the REPL's `:run`, and a `drt run` that was
/// given no words for the program, whose budget and step count must not move
/// because drt learned to pass arguments.
pub fn prepare(
    program: &Path,
    args: Option<&[String]>,
    dispatcher: Arc<Dispatcher>,
    caps: Vec<Grant>,
    budget: drt_config::Budget,
    numeric: drt_config::Numeric,
) -> Result<Solo, String> {
    let loaded = crate::modules::program_load(program)?;
    let source = match args {
        Some(words) => arg_statement(&program.display().to_string(), words) + &loaded.source,
        None => loaded.source,
    };
    prepare_source(
        &source,
        &loaded.name,
        None,
        dispatcher,
        caps,
        budget,
        numeric,
    )
}

/// [`prepare`] for source that never was a file: `drt run -c`, `drt run -`, a
/// stdlib program.
///
/// `name` is what a traceback says, and it is the only thing that differs
/// between the three. `[string "=command"]:1:` tells a reader their code came
/// from the command line rather than from a file they should go looking for;
/// the leading `=` is the engine's own convention for a chunk name that is not
/// a path, which is why a traceback does not invent quotes around it.
///
/// `args`, when given, becomes `arg` with `name` less its `=` at `arg[0]`.
pub fn prepare_source(
    source: &str,
    name: &str,
    args: Option<&[String]>,
    dispatcher: Arc<Dispatcher>,
    caps: Vec<Grant>,
    budget: drt_config::Budget,
    numeric: drt_config::Numeric,
) -> Result<Solo, String> {
    let with_arg;
    let source = match args {
        Some(words) => {
            with_arg = arg_statement(name.trim_start_matches('='), words) + source;
            with_arg.as_str()
        }
        None => source,
    };
    let engine = DiluviumEngine::new().map_err(|e| e.to_string())?;
    // The ceiling the config set (or the wide local default when there is
    // no config). What is actually reachable is the intersection with what
    // this build wires — an unwired family answers `denied` either way.
    let caps: Arc<CapSet> = CapSet::root(caps);
    Solo::load(
        &engine,
        LoadSpec {
            program: ProgramBytes::Source(source),
            name,
            budget,
            numeric,
            unsafe_stdlib: false,
            // Sealed. `drt run` is not a debugger, and the reading half of
            // `debug` -- a traceback, its own frames -- is there without
            // this.
            unsafe_debug: false,
        },
        caps,
        dispatcher,
    )
}

/// What a tick's answer means for the run: `None` while the host should
/// sleep and tick again, `Some` when the run is over — with the exit
/// status the process reports for it, or with the sentence `drt run` says
/// and [`EXIT_FAILED`]. The wording lives here so a terminal in a page
/// says what a shell says.
///
/// The status is zero for a program that ran to its end, and what it
/// asked for when it asked (`drive::EXIT`). Work a connector lost at
/// teardown outranks either: a run that lost a transaction is not
/// reported in the program's own words.
pub fn settle(next: &Next, dispatcher: &Dispatcher) -> Option<Result<u8, String>> {
    Some(match next {
        Next::Sleep(_) => return None,
        Next::Done(Outcome::Exited) => finish(dispatcher).map(|()| EXIT_OK),
        Next::Done(Outcome::Status(code)) => finish(dispatcher).map(|()| *code),
        Next::Done(Outcome::Exceeded) => Err(format!(
            "the program exhausted its instruction budget and then \
             continued: the budget was caught as an ordinary error and \
             stopped being enforced. Exit status reports it because \
             nothing else can ({BUDGET_ESCAPE_DOC})."
        )),
        Next::Failed(why) => Err(why.clone()),
        Next::Stuck { for_space: true } => Err(
            "the program is parked waiting for space in a queue this run never drains".to_string(),
        ),
        Next::Stuck { for_space: false } => Err(
            "the program is parked waiting on queues nothing in `drt run` will push to \
             (a served deployment or a swarm parent would); it will never wake"
                .to_string(),
        ),
        // `run` feeds no input queue, so a tick never asks for one.
        Next::Input => {
            Err("the program is waiting for input, and `drt run` has none to give".into())
        }
    })
}

/// The native loop: [`prepare`], then tick and sleep until [`settle`] says
/// it is over.
pub fn run(
    program: &Path,
    args: Option<&[String]>,
    dispatcher: Arc<Dispatcher>,
    caps: Vec<Grant>,
    budget: drt_config::Budget,
    numeric: drt_config::Numeric,
) -> Result<u8, String> {
    let prepared = prepare(program, args, dispatcher.clone(), caps, budget, numeric);
    drive(prepared, dispatcher)
}

/// [`run`] for source that never was a file.
pub fn run_source(
    source: &str,
    name: &str,
    args: Option<&[String]>,
    dispatcher: Arc<Dispatcher>,
    caps: Vec<Grant>,
    budget: drt_config::Budget,
    numeric: drt_config::Numeric,
) -> Result<u8, String> {
    let prepared = prepare_source(
        source,
        name,
        args,
        dispatcher.clone(),
        caps,
        budget,
        numeric,
    );
    drive(prepared, dispatcher)
}

/// The loop, shared by both, so a command and a file are driven identically.
fn drive(prepared: Result<Solo, String>, dispatcher: Arc<Dispatcher>) -> Result<u8, String> {
    // The same reactor `start` enters, for the same reason (src/runtime.rs):
    // `drt run`'s one instance is stalled by its own slow call either way,
    // but the call parks rather than blocks, so a deadline it carries is
    // the pump's to keep rather than the connector's fallback runtime's.
    let _runtime = crate::runtime::enter();
    let mut solo = prepared?;
    loop {
        let next = solo.tick(None);
        // We own the clock (the instance has none): honour the ask.
        if let Next::Sleep(how_long) = next {
            std::thread::sleep(how_long);
            continue;
        }
        if let Some(ended) = settle(&next, &dispatcher) {
            return ended;
        }
    }
}

/// The run ended; ask the connectors whether it ended cleanly.
///
/// A connector that holds state across hostcalls can lose work at teardown
/// without any call having failed -- `sql` is the one that does, and its
/// answer names the databases and what happened to them. The program is
/// already over, so this changes nothing about what ran; it decides whether
/// the process reports success for it.
///
/// Reporting it as an error rather than a warning is the point. A warning
/// on stderr is a thing a supervisor does not act on.
///
/// `drt start` calls this too, at the two places its swarm drains, because
/// a long-running deployment is the shape where an abandoned transaction is
/// most likely and least visible.
pub fn finish(dispatcher: &Dispatcher) -> Result<(), String> {
    let lost = dispatcher.finish();
    if lost.is_empty() {
        return Ok(());
    }
    Err(lost.join("; "))
}

#[cfg(test)]
mod tests {
    use super::arg_statement;

    #[test]
    fn the_statement_is_one_line_and_escapes_what_could_end_a_string() {
        assert_eq!(arg_statement("app.dlua", &[]), "arg={[0]=\"app.dlua\"} ");
        let words = [
            "a b".to_string(),
            "q\"\n\\".to_string(),
            "\u{e9}".to_string(),
        ];
        assert_eq!(
            arg_statement("./x", &words),
            "arg={[0]=\"./x\",\"a b\",\"q\\034\\010\\092\",\"\\195\\169\"} "
        );
        assert!(!arg_statement("x\ny", &words).contains('\n'));
    }
}
