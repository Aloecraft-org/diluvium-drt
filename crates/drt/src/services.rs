//! What `drt start` runs beside the program: the config blocks that serve.
//!
//! ## surface block
//!
//! - Entry points: [`Service`], what a running block is to the drive
//!   loop; [`start`], every block the config names, started; [`Running`],
//!   what `start` hands back and the loop iterates each pass.
//! - Configurable values: none of this file's own. Each row's `strict` is
//!   the one a human might change.
//! - Fan-out: [`SERVICES`], one row per block. Adding a service is adding
//!   a row here and a feature in `Cargo.toml`, and, in the module the
//!   service is about, a [`Service`] impl and the function that starts it
//!   from a root config. Nothing in `start.rs` changes.
//!
//! # Why a table
//!
//! `start.rs` named every one of these three times: a `match` on its
//! block to start it, a `cfg`d local to hold it, and a `cfg`d arm in the
//! drive loop to let it take part in a pass. The eight already had one
//! shape between them (a `report` that pushes, and for some a `collect`
//! that pops), written out by hand eight times. [`Service`] is that shape
//! with a name, and a row is a block the loop need not know by name.
//!
//! # What a service is
//!
//! Something with its own runtime on its own thread, beside the drive
//! loop, which is synchronous. It never touches the swarm. Once a pass the
//! loop hands it two closures over the root program's queues: `pop`, to
//! read what the program said to it, and `push`, to say something to the
//! program. Both are non-blocking, which is what lets a synchronous loop
//! serve an asynchronous relay without either waiting on the other.

use drt_config::RootConfig;

/// A running block, as the drive loop sees it. Both methods are called
/// once per pass, `collect` first, and neither may wait.
///
/// The defaults do nothing, for a block that only carries: `tunnel` has no
/// counters to report and no questions to ask, and is held only so that it
/// lives as long as the deployment does.
pub trait Service {
    /// Read what the root program said to this service since last pass.
    /// `pop` takes one message off the named queue of the root, or `None`
    /// when the queue is empty or not declared.
    fn collect(&mut self, pop: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
        let _ = pop;
    }

    /// Say what this service has to say to the root program. `push` puts
    /// one message on the named queue of the root and answers whether it
    /// landed; a service decides for itself what a dropped one costs.
    fn report(&mut self, push: &mut dyn FnMut(&str, &[u8]) -> bool) {
        let _ = push;
    }
}

/// How a row starts its service from the root config: `None` when the
/// config does not name its block, which is most blocks in most configs.
type Start = fn(&RootConfig) -> Result<Option<Box<dyn Service>>, String>;

/// One block that serves.
pub struct Block {
    /// The config key: `"relay"` is the `relay` block.
    pub name: &'static str,
    /// The cargo feature that compiles it in, as `Cargo.toml` spells it.
    pub feature: &'static str,
    /// Whether a build without `feature` refuses a config that names the
    /// block, rather than starting a deployment that serves nothing on the
    /// address the block asked for.
    ///
    /// Only `bridge` is, which is what `start.rs` did before this table.
    /// The other seven are ignored without a word by a build that does not
    /// carry them. That is kept here exactly as it was, because changing
    /// what a config is refused for is a decision and not a refactor; the
    /// table makes it one word per row when it is made.
    pub strict: bool,
    /// Whether the config names this block. Asked on every build, carried
    /// or not, since the config's shape does not depend on the features.
    named: fn(&RootConfig) -> bool,
    /// `None` in a build compiled without `feature`.
    start: Option<Start>,
}

impl Block {
    /// Whether this build was compiled with the block.
    pub fn carried(&self) -> bool {
        self.start.is_some()
    }
}

/// One row of [`SERVICES`]: block, feature, how to tell the config names
/// it, the function that starts it, then `strict` for the row that is.
/// The starter is compiled only under the feature, so it may name a
/// module the build leaves out.
macro_rules! service {
    ($name:literal, $feature:literal, $named:expr, $start:path) => {
        service!(@row $name, $feature, $named, $start, false)
    };
    ($name:literal, $feature:literal, $named:expr, $start:path, strict) => {
        service!(@row $name, $feature, $named, $start, true)
    };
    (@row $name:literal, $feature:literal, $named:expr, $start:path, $strict:expr) => {
        Block {
            name: $name,
            feature: $feature,
            strict: $strict,
            named: $named,
            #[cfg(feature = $feature)]
            start: Some($start),
            #[cfg(not(feature = $feature))]
            start: None,
        }
    };
}

/// Every block that serves, carried by this build or not, in the order
/// they start and the order they take part in a pass.
pub const SERVICES: &[Block] = &[
    // Its events and questions reach the root over the queue bridge, so
    // presence, metering and arbitration arrive as ordinary messages a
    // supervisor already knows how to read.
    service!(
        "relay",
        "relay",
        |config| config.relay.is_some(),
        crate::relay::service
    ),
    // Stateless, so it has nothing to ask and nothing to answer: it only
    // reports its counters.
    service!(
        "stun",
        "stun",
        |config| config.stun.is_some(),
        crate::stun::service
    ),
    // The websockify-style bridge: an `opened` and a `closed` per
    // connection. It only carries and reports; nothing is asked of the
    // program.
    service!(
        "bridge",
        "bridge",
        |config| config.bridge.is_some(),
        crate::bridge::service,
        strict
    ),
    // Unlike STUN it has things to say per event -- an allocation closing
    // is a byte count a meter must not miss -- so it carries those as they
    // happen and the counters on the timer.
    service!(
        "turn",
        "turn",
        |config| config.turn.is_some(),
        crate::turn::service
    ),
    // The one subsystem here that both reports and takes orders. Its
    // reports are peer stats and roaming; its orders are where a peer
    // turned out to be, which is the half of a hole punch a config cannot
    // know and a program can.
    service!(
        "wireguard",
        "wireguard",
        |config| config.wireguard.is_some(),
        crate::wireguard::service
    ),
    // A browser reaching this process directly, over a data channel. Like
    // WireGuard it both reports and takes orders -- its reports are its own
    // presence record and the sessions and streams it carries; its orders
    // are a browser's record to open a session from -- because how the two
    // records met is signaling, and signaling is the program's.
    service!(
        "webrtc",
        "webrtc",
        |config| config.webrtc.is_some(),
        crate::webrtc::service
    ),
    // The NAT diagnostic. A rendezvous program deciding whether to offer a
    // direct path or a relay is asking exactly what this answers, and
    // asking it from inside the deployment asks it about the deployment's
    // own network rather than about whatever shell ran the verb.
    service!(
        "netcheck",
        "netcheck",
        |config| config.netcheck.is_some(),
        crate::netcheck::service
    ),
    // Last because it is the one that only carries: it has no counters to
    // report and no questions to ask, so it takes no part in a pass.
    service!(
        "tunnel",
        "tunnel",
        |config| config.tunnel.is_some(),
        crate::tunnel::service
    ),
];

/// The services a deployment is running, in the order they started.
///
/// Dropped last started, first stopped, which is the order the locals
/// this replaces were dropped in.
#[derive(Default)]
pub struct Running(Vec<Box<dyn Service>>);

impl Running {
    /// Each running service, in the order they started, for one pass.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Box<dyn Service>> {
        self.0.iter_mut()
    }

    /// How many are running.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the config named none this build carries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        while let Some(service) = self.0.pop() {
            drop(service);
        }
    }
}

/// Start every block the config names, in [`SERVICES`]' order. The first
/// that cannot start ends it, and the ones already up are dropped.
pub fn start(config: &RootConfig) -> Result<Running, String> {
    let mut running = Running::default();
    for block in SERVICES {
        match block.start {
            Some(start) => running.0.extend(start(config)?),
            None if block.strict && (block.named)(config) => {
                return Err(format!(
                    "the config names a `{name}` block and this build has no `{feature}` \
                     feature (it is in `full`)",
                    name = block.name,
                    feature = block.feature
                ));
            }
            None => {}
        }
    }
    Ok(running)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One block, one row: a second would start the same block twice and
    /// bind its port twice.
    #[test]
    fn a_block_has_one_row() {
        for (i, b) in SERVICES.iter().enumerate() {
            assert!(
                SERVICES[..i].iter().all(|a| a.name != b.name),
                "`{}` has two rows",
                b.name
            );
        }
    }

    /// A row is carried exactly when its feature is on. Asked of `cli`'s
    /// own probe of the features, a list this table does not write.
    #[test]
    fn a_row_is_carried_when_its_feature_is_on() {
        let features = crate::cli::enabled_features();
        for b in SERVICES {
            assert_eq!(
                b.carried(),
                features.contains(&b.feature),
                "`{}` and `{}` disagree",
                b.name,
                b.feature
            );
        }
    }

    /// A config that names no block starts nothing, on any build.
    #[test]
    fn a_config_naming_no_block_starts_nothing() {
        let running = start(&RootConfig::default()).expect("nothing to refuse");
        assert!(running.is_empty());
        assert_eq!(running.len(), 0);
    }

    /// Every row can tell a config that names its block from one that does
    /// not: `named` is hand-written per row, and a row reading its
    /// neighbour's block would refuse or ignore the wrong one.
    #[test]
    fn a_row_reads_its_own_block() {
        let empty = RootConfig::default();
        for b in SERVICES {
            assert!(
                !(b.named)(&empty),
                "`{}` reads as named in an empty config",
                b.name
            );
        }
    }

    /// `bridge` is the one block a build without it refuses by name, in
    /// the words `start.rs` used.
    #[cfg(not(feature = "bridge"))]
    #[test]
    fn a_bridge_block_is_refused_by_a_build_without_it() {
        let config: RootConfig =
            serde_json::from_str(r#"{"bridge": {"bind": "127.0.0.1:0", "to": "127.0.0.1:1"}}"#)
                .expect("a bridge block parses on every build");
        assert_eq!(
            start(&config).err().as_deref(),
            Some(
                "the config names a `bridge` block and this build has no `bridge` \
                 feature (it is in `full`)"
            )
        );
    }
}
