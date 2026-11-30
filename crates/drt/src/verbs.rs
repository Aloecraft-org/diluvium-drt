//! The verbs a profile may leave out, and how the command line reaches them.
//!
//! ## surface block
//!
//! - Entry points: [`Call`], one parsed verb, which `cli::Command` carries
//!   as its `Verb` variant; [`Call::run`] and [`Call::run_early`], which
//!   `cli::main` calls; [`carried`], the verbs this build has, for
//!   `buildinfo`.
//! - Configurable values: none.
//! - Fan-out: [`VERBS`], one row per verb. Adding a verb is adding a row
//!   here and, in the module the verb is about, its arguments (a
//!   `clap::Args` struct whose doc comment is its `--help`) and the
//!   function that runs them. Nothing in `cli.rs` changes.
//!
//! # Why a table
//!
//! Each of these was a variant of `cli::Command` under a `cfg`, its flags
//! declared there and its body an arm of `cli::main`: a WireGuard config
//! check and a NAT diagnostic lived in the file that parses the command
//! line. A verb is data, like a connector family (`connectors.rs`): a
//! name, the feature that compiles it in, how to parse it and how to run
//! it. The verbs every build has (`run`, `start`, `repl` and the rest)
//! stay variants of `cli::Command`, because a page drives those through
//! its own loop and matches on them by name.
//!
//! # How clap sees it
//!
//! [`Call`] implements `clap::Subcommand` by hand and `cli::Command`
//! flattens it, so every carried row is an ordinary subcommand: `--help`
//! lists it, the completion scripts complete it, and a mistake in its
//! flags is the same clap error any other verb gives.

use std::any::Any;
use std::path::Path;
use std::process::ExitCode;

use drt_config::RootConfig;

/// When a verb runs, which decides what it is handed.
// A build that carries no row of one kind constructs none of it.
#[allow(dead_code)]
enum Run {
    /// Before the root config is assembled, with `--config`'s path. For a
    /// verb that must load the config itself: `ldap` wires one connector
    /// from it, and assembling the usual way first would ask a
    /// `{"prompt": ..}` bind password twice.
    Early(fn(&dyn Any, Option<&Path>) -> ExitCode),
    /// With the root config every verb gets, after its connectors are
    /// wired and its grants checked. A bad `--config` is refused before a
    /// verb here runs, whether or not the verb reads it.
    Configured(fn(&dyn Any, &RootConfig) -> ExitCode),
}

/// What a row has in a build compiled with its feature.
struct Carried {
    /// The subcommand: its name, flags and help.
    command: fn() -> clap::Command,
    /// The subcommand's matches to the verb's own arguments, boxed so one
    /// table holds every verb's.
    parse: fn(&clap::ArgMatches) -> Result<Box<dyn Any>, clap::Error>,
    run: Run,
}

/// One verb.
pub struct Verb {
    /// What is typed after `drt`.
    pub name: &'static str,
    /// The cargo feature that compiles it in, as `Cargo.toml` spells it.
    /// Two verbs may share one: `p2p` and `kv` do.
    pub feature: &'static str,
    /// `None` in a build compiled without `feature`.
    carried: Option<Carried>,
}

impl Verb {
    /// Whether this build was compiled with the verb.
    pub fn carried(&self) -> bool {
        self.carried.is_some()
    }
}

/// One row of [`VERBS`]: name, feature, the verb's arguments, then when
/// it runs and the function that runs it. Everything after the feature is
/// compiled only under it, so it may name a module the build leaves out.
macro_rules! verb {
    ($name:literal, $feature:literal, $args:ty, $when:ident($run:path)) => {
        Verb {
            name: $name,
            feature: $feature,
            #[cfg(feature = $feature)]
            carried: Some(Carried {
                command: || <$args as clap::Args>::augment_args(clap::Command::new($name)),
                parse: |matches| {
                    Ok(Box::new(<$args as clap::FromArgMatches>::from_arg_matches(
                        matches,
                    )?))
                },
                run: Run::$when(|args, with| {
                    $run(
                        args.downcast_ref::<$args>()
                            .expect("a row runs the arguments it parsed"),
                        with,
                    )
                }),
            }),
            #[cfg(not(feature = $feature))]
            carried: None,
        }
    };
}

/// Every verb a profile may leave out, carried by this build or not, in
/// the order `drt --help` lists them.
pub const VERBS: &[Verb] = &[
    verb!(
        "wg",
        "wireguard",
        crate::wireguard::Verb,
        Configured(crate::wireguard::verb)
    ),
    verb!(
        "ssh",
        "connector-ssh",
        crate::ssh::Verb,
        Configured(crate::ssh::verb)
    ),
    verb!(
        "ldap",
        "connector-ldap",
        crate::ldap::Verb,
        Early(crate::ldap::verb)
    ),
    verb!("p2p", "p2p", crate::p2p::Verb, Configured(crate::p2p::verb)),
    verb!("kv", "p2p", crate::kv::Verb, Configured(crate::kv::verb)),
    verb!(
        "tunnel",
        "tunnel",
        crate::tunnel::Verb,
        Configured(crate::tunnel::verb)
    ),
    verb!(
        "netcheck",
        "netcheck",
        crate::netcheck::Verb,
        Configured(crate::netcheck::verb)
    ),
];

/// The verbs this build has, in [`VERBS`]' order.
pub fn carried() -> impl Iterator<Item = &'static str> {
    VERBS.iter().filter(|v| v.carried()).map(|v| v.name)
}

/// One verb off the command line, parsed: the row, and the arguments that
/// row's `parse` made.
pub struct Call {
    run: &'static Run,
    args: Box<dyn Any>,
}

impl Call {
    /// Whether this verb runs before the root config is assembled.
    pub fn is_early(&self) -> bool {
        matches!(self.run, Run::Early(_))
    }

    /// Run an early verb, with `--config`'s path. `cli::main` asks
    /// [`Call::is_early`] first; asked of any other verb this is a
    /// failure said by name rather than a verb run without its config.
    pub fn run_early(&self, config: Option<&Path>) -> ExitCode {
        match self.run {
            Run::Early(run) => run(self.args.as_ref(), config),
            Run::Configured(_) => {
                eprintln!("drt: this verb runs with the root config, and was run before it");
                ExitCode::FAILURE
            }
        }
    }

    /// Run a verb with the root config. An early verb has already run by
    /// the time `cli::main` gets here, so it is refused the same way.
    pub fn run(&self, config: &RootConfig) -> ExitCode {
        match self.run {
            Run::Configured(run) => run(self.args.as_ref(), config),
            Run::Early(_) => {
                eprintln!("drt: this verb runs before the root config, and was run after it");
                ExitCode::FAILURE
            }
        }
    }
}

// depth: clap's two traits, which is all "an ordinary subcommand" takes

impl clap::FromArgMatches for Call {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let Some((name, sub)) = matches.subcommand() else {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::MissingSubcommand,
                "a verb is required\n",
            ));
        };
        // `has_subcommand` is what sent clap here, so a name with no
        // carried row is clap and this file disagreeing; say so as an
        // argument error rather than panic on someone's command line.
        let Some(carried) = VERBS
            .iter()
            .find(|v| v.name == name)
            .and_then(|v| v.carried.as_ref())
        else {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::InvalidSubcommand,
                format!("this build does not carry the verb '{name}'\n"),
            ));
        };
        Ok(Call {
            run: &carried.run,
            args: (carried.parse)(sub)?,
        })
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

impl clap::Subcommand for Call {
    fn augment_subcommands(command: clap::Command) -> clap::Command {
        VERBS
            .iter()
            .filter_map(|v| v.carried.as_ref())
            .fold(command, |command, carried| {
                command.subcommand((carried.command)())
            })
    }

    fn augment_subcommands_for_update(command: clap::Command) -> clap::Command {
        Self::augment_subcommands(command)
    }

    fn has_subcommand(name: &str) -> bool {
        carried().any(|verb| verb == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One name, one row: clap would refuse a second subcommand of the
    /// same name only at run time, on every command line.
    #[test]
    fn a_verb_has_one_row() {
        for (i, v) in VERBS.iter().enumerate() {
            assert!(
                VERBS[..i].iter().all(|a| a.name != v.name),
                "'{}' has two rows",
                v.name
            );
        }
    }

    /// A row is carried exactly when its feature is on. Asked of `cli`'s
    /// own probe of the features, a list this table does not write.
    #[test]
    fn a_row_is_carried_when_its_feature_is_on() {
        let features = crate::cli::enabled_features();
        for v in VERBS {
            assert_eq!(
                v.carried(),
                features.contains(&v.feature),
                "'{}' and `{}` disagree",
                v.name,
                v.feature
            );
        }
    }

    /// Every carried row is a subcommand clap lists, with help of its own:
    /// what `--help` and the completion scripts are generated from.
    #[test]
    fn every_carried_verb_is_a_subcommand_with_help() {
        use clap::CommandFactory;
        let cli = crate::cli::Cli::command();
        for name in carried() {
            let sub = cli
                .find_subcommand(name)
                .unwrap_or_else(|| panic!("'{name}' is carried and clap does not list it"));
            assert!(sub.get_about().is_some(), "'{name}' has no help");
        }
    }
}
