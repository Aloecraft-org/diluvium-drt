//! `drt p2p`: one verb for peer-to-peer sessions (`doc/P2P.md`).
//!
//! > With no `--relay` and no `--fallback`, no machine other than the two
//! > ends carries a byte of the session. When no such path exists,
//! > `drt p2p` fails and says so.
//!
//! The bare command is direct, and every way a third machine can enter
//! the path is a flag the user typed. A signalling server carries one
//! record each way and never a byte of the session; a relay carries every
//! byte, so it is asked for by name.
//!
//! ## surface block
//!
//! - Entry points: [`Args`], the command line; [`Verb`] and [`verb`],
//!   `drt p2p` as a row of `verbs::VERBS`; [`resolve`], the file's
//!   `default` and `commands.p2p` blocks and the flags merged into one
//!   [`Role`]; [`run`], that role
//!   carried out, returning the exit status (a call's command's, else 0);
//!   [`from_tunnel`], what `drt tunnel` was given, as this verb takes it
//!   (§9).
//! - Configurable: [`STATUS_TOKEN_MIN`], the shortest `--status-token-file`
//!   taken; each module lists its own.
//! - Fan-out: [`Role`], the five roles, and the one match on it in [`run`];
//!   the modules: [`peer`] (peer addresses, port maps, forward targets),
//!   [`http`] (the profile's requests), [`call`], [`serve`] (the host
//!   behind listen and park, and listen itself), [`park`], [`signal`] (a
//!   listening peer's own signalling port), [`listen_ws`] (WebSockets in,
//!   one forward out).

pub mod call;
pub mod cloudflare;
pub mod http;
pub mod listen_ws;
pub mod park;
pub mod peer;
pub mod serve;
pub mod signal;

use std::collections::BTreeMap;
use std::path::PathBuf;

use drt_config::{ForwardTargets, P2pConfig, RootConfig, Secret, TunnelConfig};
use drt_rtc::Cidr;

use call::Dial;
use peer::{ForwardSpec, HostSpec, Peer, PortMap};

/// The shortest status token: a server reachable from anywhere answers
/// whoever holds it with every name it holds.
pub const STATUS_TOKEN_MIN: usize = 16;

/// `drt p2p`'s command line. Each flag is one key of the `commands.p2p` block under
/// its name (`-p` is `ports`, `-P` `forward_ports`, `-A` `all_ports`,
/// `--H` the `headers` map); [`resolve`] merges them over the file. The
/// command after `--` is the one exception: it is the invocation's, not
/// the file's.
#[derive(clap::Args, Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// The peer to call: drt://host[:port]/v1/<name> at a signalling
    /// server, drt+<service>://… to open one of its named services, a bare
    /// host (drt://), an http(s):// URL as written, a record or a file
    /// holding one (direct mode: nothing is sent). Absent with --park,
    /// --listen, --listen-ws or --match.
    #[arg(value_name = "PEER")]
    pub peer: Option<String>,
    /// Print the canonical form of a peer address and exit: one spelling
    /// for every form that names the same peer, for keying things by peer.
    #[arg(long, value_name = "PEER")]
    pub show: Option<String>,
    /// Map a port, in ssh -L's shape: <local>:<remote> binds 127.0.0.1:<local>
    /// and asks the far side for <remote> on each connection; :<remote>
    /// makes stdio ask for it; <local> alone asks for whatever the far side
    /// forwards to. <remote> is a port, a service name, or host:port.
    /// Repeatable. Without -p, stdio is the session (the ProxyCommand form).
    #[arg(short = 'p', value_name = "LOCAL:REMOTE")]
    pub ports: Vec<String>,
    /// Carry the session through this peer, which calls the destination
    /// for you. A wss:// relay URL carries bytes to the label it names.
    #[arg(long, value_name = "PEER")]
    pub relay: Option<String>,
    /// Like --relay, but tried only when no direct path exists.
    #[arg(long, value_name = "PEER")]
    pub fallback: Option<String>,
    /// Answer calls for a name at this signalling server
    /// (drt://host/v1/<name>), serving --forward; or hold a leg at a wss://
    /// relay's /park URL.
    #[arg(long, value_name = "SIGNALLING")]
    pub park: Option<String>,
    /// Serve --forward on this UDP port with a fixed record, which is
    /// printed with the command that calls it. No signalling unless
    /// --signal.
    #[arg(long, value_name = "PORT")]
    pub listen: Option<u16>,
    /// Be a signalling server on this TCP port: the reference server for
    /// doc/doc_old/DRT-Signalling.md. Names are claimed by the first answerer token
    /// to poll them; a caller token is optional, so without one anyone may
    /// call a name. Admission is by token, not origin, so every reply
    /// carries access-control-allow-origin: *. Put a TLS terminator in
    /// front for pages on https:// origins.
    #[arg(long = "match", value_name = "PORT")]
    pub match_port: Option<u16>,
    /// Accept plain WebSockets on this TCP port and splice each to the one
    /// --forward: host:port, as websockify does, or drt://… out over p2p.
    /// Answers websockify's `binary` subprotocol. The page never names the
    /// target, so a bare --forward is refused. Plain ws only: serve on
    /// localhost, or behind a TLS terminator as with --match.
    #[arg(long = "listen-ws", value_name = "PORT")]
    pub listen_ws: Option<u16>,
    /// Who may connect to --listen, --listen-ws or --match: an address to bind (default
    /// 127.0.0.1), 0.0.0.0 for anyone, or a CIDR such as a WireGuard subnet,
    /// which admits that range and binds this machine's address inside it.
    #[arg(long, value_name = "ADDRESS|CIDR")]
    pub host: Option<String>,
    /// With --park: admit callers from this range only. Sent to the
    /// signalling server and checked here as well. Repeatable.
    #[arg(long, value_name = "CIDR")]
    pub accept: Vec<String>,
    /// With --park: let the signalling server pair this side with another
    /// parked peer by telling it whom to call: * for any name at the server
    /// it is parked at, or drt://<server>/v1/<glob> for a name pattern at a
    /// named server. Without it, such a request is declined and the server
    /// is told so.
    #[arg(long, value_name = "ALLOW")]
    pub pair: Option<String>,
    /// With --park: a caller may ask for a Cloudflare quick tunnel to the
    /// --forward (127.0.0.1:<port>, HTTP or WebSocket), and is answered with
    /// its https://….trycloudflare.com URL, by the plugin wired as
    /// `plugins.cloudflare`. With a peer: ask it for one, print the URL and
    /// exit. Cloudflare carries every byte, and anyone with the URL reaches
    /// the port: a token or --accept limits who may ask for the URL, not
    /// who may use it.
    #[arg(long)]
    pub cloudflare: bool,
    /// What --listen or --park serves: host:port for one target;
    /// ssh://host:port for one target as the named service ssh; a host
    /// with -P or -A for its ports; drt://… for another DRT peer; - for
    /// this process's stdio; absent for the REPL, through the built-in SSH
    /// server (service ssh) and as raw terminal bytes (service repl).
    /// Bare --forward is a relay: the caller names the destination.
    /// Repeatable for several host:port or scheme://host:port targets, of
    /// which a caller names one (-p <local>:<host:port>).
    #[arg(long, value_name = "TARGET", num_args = 0..=1, default_missing_value = "")]
    pub forward: Vec<String>,
    /// With --forward <host>: every port of it.
    #[arg(short = 'A')]
    pub all_ports: bool,
    /// With --forward <host>: these ports of it, 80,8080:8090,31200.
    #[arg(short = 'P', value_name = "PORTS")]
    pub forward_ports: Option<String>,
    /// With --listen: also answer the caller's signalling request on this
    /// TCP port (bare: one the system chooses), so a caller needs an
    /// address and not the record. Answers POST / and /v1/<any>/calls, with
    /// access-control-allow-origin: *.
    #[arg(long, value_name = "PORT", num_args = 0..=1, default_missing_value = "0")]
    pub signal: Option<u16>,
    /// A STUN server (host:port) asked for this side's public address, so
    /// a peer behind another NAT has one to reach. Repeatable.
    #[arg(long, value_name = "HOST:PORT")]
    pub stun: Vec<String>,
    /// The answerer's DTLS fingerprint, as the listening side prints it
    /// (SHA256:…). A record whose fingerprint differs is refused: the
    /// defence against a signalling server answering with its own.
    #[arg(long, alias = "fingerp", value_name = "SHA256:…")]
    pub fingerprint: Option<String>,
    /// A header for the signalling side, name=value; auth=<token> is
    /// shorthand for Authorization: Bearer <token>. Never reaches the peer.
    /// Repeatable.
    #[arg(long = "H", value_name = "NAME=VALUE")]
    pub header: Vec<String>,
    /// With --park: the token for the signalling server, as Authorization:
    /// Bearer, read from this file before every request. Replace the file
    /// (a renewed JWT) and the next poll carries the new token; the name
    /// and open sessions stay. Not beside -H auth= or Authorization.
    #[arg(long = "token-file", value_name = "FILE")]
    pub token_file: Option<PathBuf>,
    /// With --match: names held at once.
    #[arg(long, value_name = "NAMES")]
    pub capacity: Option<usize>,
    /// With --match: a JSON file declaring topics, each with its tokens and
    /// their roles (park, call, read, write), and with a jwt block the
    /// roles each directory group in a JWT holds. A name inside a topic is
    /// drt://<server>/v1/<topic>/<name>, and every request there takes a
    /// token of that topic. Bare /v1/<name> names are unchanged.
    #[arg(long, value_name = "FILE")]
    pub topics: Option<PathBuf>,
    /// With --match: also keep a key-value store, in a SQLite database in
    /// this directory, at /v1/<topic>/kv/<key> (doc/doc_old/DRT-Signalling.md §10).
    /// With --topics a request takes a token of its topic with read or
    /// write; without, whoever reaches the port may read and write.
    #[arg(long, value_name = "DIR")]
    pub kv: Option<PathBuf>,
    /// With --match: serve GET /v1/status, what the server holds now
    /// (names, topics, calls, kv), to a request carrying Authorization:
    /// Bearer <the token in this file>. Without it there is no status.
    /// The token is 16 or more of A-Z, a-z, 0-9 and -._~+/=.
    #[arg(long = "status-token-file", value_name = "FILE")]
    pub status_token_file: Option<PathBuf>,
    /// Trust this PEM certificate beside the public roots, for a signalling
    /// server behind an internal CA. Repeatable; added, never substituted.
    #[arg(long = "extra-root", value_name = "PEM")]
    pub extra_root: Vec<PathBuf>,
    /// The REPL's authorized_keys file, in place of ~/.ssh/authorized_keys.
    #[arg(long = "authorized-keys", value_name = "FILE")]
    pub authorized_keys: Option<PathBuf>,
    /// After --: a command to run once the call is up and every -p port is
    /// bound. drt exits when it does, with its exit status, and the call
    /// ends with it, as with `ssh -L … host cmd`. For a client with no
    /// ProxyCommand: drt p2p <peer> -p 13389 -- xfreerdp
    /// /v:localhost:13389. Needs a -p <local>; the command's stdio is its
    /// own. Command line only, not a key of the `commands.p2p` block.
    #[arg(last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// What the serving side needs beside its forward.
#[derive(Debug, Clone, Default)]
pub struct ServeSettings {
    pub authorized_keys: Option<PathBuf>,
    pub identity_file: Option<PathBuf>,
    /// For a `drt://` forward: how the forwarder calls.
    pub stun: Vec<String>,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct CallRole {
    pub peer: Peer,
    /// What a relay is told to call (§4.1): the peer as typed, or its
    /// record when that was read from a file.
    pub destination: String,
    pub maps: Vec<PortMap>,
    pub dial: Dial,
    pub relay: Option<Peer>,
    pub fallback: Option<Peer>,
    /// The command after `--`: run once the ports are bound, and its exit
    /// ends the call. Empty for none.
    pub command: Vec<String>,
    /// `--cloudflare`: ask for a tunnel's URL instead of a session.
    pub cloudflare: bool,
}

#[derive(Debug)]
pub struct ParkRole {
    pub signalling: Peer,
    pub forward: ForwardSpec,
    pub accept: Vec<Cidr>,
    /// Whom the server may tell this side to call; `None` declines all.
    pub pair: Option<park::PairRule>,
    /// `--cloudflare`: answer a tunnel request with a Cloudflare quick
    /// tunnel to the forward.
    pub cloudflare: bool,
    pub headers: Vec<(String, String)>,
    /// `--token-file`: the token, read again before every request.
    pub token_file: Option<PathBuf>,
    pub stun: Vec<String>,
    pub settings: ServeSettings,
}

#[derive(Debug)]
pub struct ListenRole {
    pub port: u16,
    pub host: HostSpec,
    pub forward: ForwardSpec,
    /// `Some(0)`: a port the system chooses.
    pub signal: Option<u16>,
    pub stun: Vec<String>,
    pub settings: ServeSettings,
}

#[derive(Debug)]
pub struct MatchRole {
    pub port: u16,
    pub host: HostSpec,
    pub capacity: usize,
    /// The `--topics` file, read when the server starts and again whenever
    /// it changes.
    pub topics: Option<PathBuf>,
    /// `--kv`: the directory the kv database lives in; none, no kv.
    pub kv: Option<PathBuf>,
    /// `--status-token-file`, read: what `GET /v1/status` takes; none, no
    /// status.
    pub status_token: Option<StatusToken>,
}

/// A match server's status token, read and checked. Its `Debug` does not
/// print it.
#[derive(Clone, PartialEq, Eq)]
pub struct StatusToken(pub String);

impl std::fmt::Debug for StatusToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StatusToken(..)")
    }
}

impl StatusToken {
    /// The token as `what` names it, checked: it rides in `Authorization:
    /// Bearer`, unescaped, so its characters are a topic token's.
    pub fn parse(value: &str, what: &str) -> Result<StatusToken, String> {
        let value = value.trim();
        if value.len() < STATUS_TOKEN_MIN
            || !value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._~+/=".contains(c))
        {
            return Err(format!(
                "{what}: a status token is {STATUS_TOKEN_MIN} or more of A-Z, a-z, 0-9 and -._~+/="
            ));
        }
        Ok(StatusToken(value.to_string()))
    }
}

/// The five roles (`doc/P2P.md` §2).
#[derive(Debug)]
pub enum Role {
    Call(CallRole),
    Park(ParkRole),
    Listen(ListenRole),
    ListenWs(listen_ws::ListenWsRole),
    Match(MatchRole),
}

#[derive(Debug)]
pub struct Resolved {
    pub role: Role,
    pub extra_roots: Vec<PathBuf>,
    pub extra_roots_key: &'static str,
}

/// Where a key came from, so a conflict names the line and the flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    File,
    Flag,
}

fn spelled(key: &str, from: From) -> String {
    match from {
        From::File => format!("`commands.p2p.{key}` in the config"),
        From::Flag => match key {
            "peer" => "the peer on the command line".to_string(),
            "ports" => "`-p`".to_string(),
            "forward_ports" => "`-P`".to_string(),
            "all_ports" => "`-A`".to_string(),
            "headers" => "`--H`".to_string(),
            "match" => "`--match`".to_string(),
            "status_token" => "`--status-token-file`".to_string(),
            other => format!("`--{}`", other.replace('_', "-")),
        },
    }
}

/// The file's `default` and `commands.p2p` blocks (or a deprecated
/// top-level `p2p` or `tunnel` block, read as `commands.p2p`) and the
/// flags, merged into one [`Role`], in that order: each replaces the one
/// before per key. Two roles in one invocation are refused by name and
/// source, as `drt tunnel` refused two modes.
pub fn resolve(config: &RootConfig, flags: &Args) -> Result<Resolved, String> {
    resolve_with(config, flags, &drt_platform::prompt::terminal)
}

/// [`resolve`], with the terminal a `{"prompt": ..}` header is read from
/// passed in, so a test can be the person typing.
pub fn resolve_with(
    config: &RootConfig,
    flags: &Args,
    prompt: drt_config::secret::Prompter<'_>,
) -> Result<Resolved, String> {
    let named: Vec<&str> = [
        config.commands.p2p.as_ref().map(|_| "`commands.p2p`"),
        config.p2p.as_ref().map(|_| "`p2p`"),
        config.tunnel.as_ref().map(|_| "`tunnel`"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let [a, b, ..] = named[..] {
        return Err(format!(
            "the config names both {a} and {b}; both are `commands.p2p` now, so keep one"
        ));
    }
    let mut f: P2pConfig = match (&config.commands.p2p, &config.p2p, &config.tunnel) {
        (Some(p), _, _) | (None, Some(p), _) => p.clone(),
        (None, None, Some(t)) => {
            let (block, warnings) = from_tunnel_block(t)?;
            for w in warnings {
                eprintln!("drt p2p: {w}");
            }
            block
        }
        (None, None, None) => P2pConfig::default(),
    };
    // `default` first: a key the block names replaces it whole.
    let mut extra_roots_default = false;
    if f.stun.is_empty() {
        f.stun = config.defaults.stun.clone();
    }
    if f.extra_roots.is_empty() && !config.defaults.extra_roots.is_empty() {
        f.extra_roots = config.defaults.extra_roots.clone();
        extra_roots_default = true;
    }
    let f = &f;

    // One key, one source, the flag's when both name it.
    fn pick<T: Clone>(flag: Option<&T>, file: Option<&T>) -> Option<(T, From)> {
        match (flag, file) {
            (Some(v), _) => Some((v.clone(), From::Flag)),
            (None, Some(v)) => Some((v.clone(), From::File)),
            (None, None) => None,
        }
    }
    let peer = pick(flags.peer.as_ref(), f.peer.as_ref());
    let ports = if flags.ports.is_empty() {
        (!f.ports.is_empty()).then(|| (f.ports.clone(), From::File))
    } else {
        Some((flags.ports.clone(), From::Flag))
    };
    let relay = pick(flags.relay.as_ref(), f.relay.as_ref());
    let fallback = pick(flags.fallback.as_ref(), f.fallback.as_ref());
    let park = pick(flags.park.as_ref(), f.park.as_ref());
    let listen = pick(flags.listen.as_ref(), f.listen.as_ref());
    let matching = pick(flags.match_port.as_ref(), f.match_port.as_ref());
    let listen_ws = pick(flags.listen_ws.as_ref(), f.listen_ws.as_ref());
    let host = pick(flags.host.as_ref(), f.host.as_ref());
    let accept = if flags.accept.is_empty() {
        (!f.accept.is_empty()).then(|| (f.accept.clone(), From::File))
    } else {
        Some((flags.accept.clone(), From::Flag))
    };
    let pair = pick(flags.pair.as_ref(), f.pair.as_ref());
    let cloudflare = if flags.cloudflare {
        Some((true, From::Flag))
    } else {
        f.cloudflare.then_some((true, From::File))
    };
    let forward = if flags.forward.is_empty() {
        f.forward.as_ref().map(|t| (t.entries(), From::File))
    } else {
        Some((flags.forward.clone(), From::Flag))
    };
    let all_ports = if flags.all_ports {
        Some((true, From::Flag))
    } else {
        f.all_ports.then_some((true, From::File))
    };
    let forward_ports = pick(flags.forward_ports.as_ref(), f.forward_ports.as_ref());
    let signal = pick(flags.signal.as_ref(), f.signal.as_ref());
    let stun = if flags.stun.is_empty() {
        f.stun.clone()
    } else {
        flags.stun.clone()
    };
    let fingerprint = pick(flags.fingerprint.as_ref(), f.fingerprint.as_ref());
    let capacity = pick(flags.capacity.as_ref(), f.capacity.as_ref());
    let topics = pick(flags.topics.as_ref(), f.topics.as_ref());
    let kv = pick(flags.kv.as_ref(), f.kv.as_ref());
    let token_file = pick(flags.token_file.as_ref(), f.token_file.as_ref());
    // A flag names a file; the block's key is a Secret. Read only for a
    // match, so another role's refusal never reads it.
    let status_token = match (&flags.status_token_file, &f.status_token) {
        (Some(path), _) => Some((
            Secret::From(drt_config::secret::Source::File(path.clone())),
            From::Flag,
        )),
        (None, Some(secret)) => Some((secret.clone(), From::File)),
        (None, None) => None,
    };
    let authorized_keys = pick(flags.authorized_keys.as_ref(), f.authorized_keys.as_ref());
    let (extra_roots, extra_roots_key) = if !flags.extra_root.is_empty() {
        (flags.extra_root.clone(), "--extra-root")
    } else if extra_roots_default {
        (f.extra_roots.clone(), "default.extra_roots")
    } else {
        (f.extra_roots.clone(), "commands.p2p.extra_roots")
    };
    let headers = headers(&f.headers, &flags.header, prompt)?;
    let headers_from = if !flags.header.is_empty() {
        Some(From::Flag)
    } else if !f.headers.is_empty() {
        Some(From::File)
    } else {
        None
    };

    // One role, named by the key that chose it.
    let roles: Vec<(&str, From)> = [
        ("peer", peer.as_ref().map(|(_, s)| *s)),
        ("park", park.as_ref().map(|(_, s)| *s)),
        ("listen", listen.as_ref().map(|(_, s)| *s)),
        ("listen_ws", listen_ws.as_ref().map(|(_, s)| *s)),
        ("match", matching.as_ref().map(|(_, s)| *s)),
    ]
    .into_iter()
    .filter_map(|(name, from)| from.map(|from| (name, from)))
    .collect();
    if let [(a, sa), (b, sb), ..] = roles[..] {
        return Err(format!(
            "{} and {} name two roles; a p2p is one call, one park, one listen, one listen-ws, \
             or one match",
            spelled(a, sa),
            spelled(b, sb)
        ));
    }
    // A key from another role, named rather than ignored.
    let belongs = |key: &str, owner: &str, present: Option<From>| match present {
        Some(from) => Err(format!(
            "{} belongs with {owner}, and this is not one",
            spelled(key, from)
        )),
        None => Ok(()),
    };
    let from = |o: &Option<(String, From)>| o.as_ref().map(|(_, s)| *s);
    let from_path = |o: &Option<(PathBuf, From)>| o.as_ref().map(|(_, s)| *s);
    let settings = |stun: &Vec<String>, headers: &Vec<(String, String)>| ServeSettings {
        authorized_keys: authorized_keys.as_ref().map(|(p, _)| p.clone()),
        identity_file: f.identity_file.clone(),
        stun: stun.clone(),
        headers: headers.clone(),
    };
    let serving_only = |role: &str| -> Result<(), String> {
        belongs("ports", "a call", ports.as_ref().map(|(_, s)| *s))?;
        belongs("fingerprint", "a call", from(&fingerprint))?;
        belongs("fallback", "a call", from(&fallback))?;
        let _ = role;
        Ok(())
    };
    let role = match (peer, park, listen, matching) {
        (None, None, None, None) if listen_ws.is_some() => {
            serving_only("a listen-ws")?;
            belongs("cloudflare", "a call or a park", cloudflare.map(|(_, s)| s))?;
            belongs("accept", "a park", accept.as_ref().map(|(_, s)| *s))?;
            belongs("pair", "a park", from(&pair))?;
            belongs("signal", "a listen", signal.as_ref().map(|(_, s)| *s))?;
            belongs("capacity", "a match", capacity.as_ref().map(|(_, s)| *s))?;
            belongs("topics", "a match", topics.as_ref().map(|(_, s)| *s))?;
            belongs("kv", "a match", kv.as_ref().map(|(_, s)| *s))?;
            belongs(
                "status_token",
                "a match",
                status_token.as_ref().map(|(_, s)| *s),
            )?;
            belongs("relay", "a call or a park", from(&relay))?;
            belongs(
                "authorized_keys",
                "a park or a listen",
                authorized_keys.as_ref().map(|(_, s)| *s),
            )?;
            let (port, _) = listen_ws.expect("checked");
            let host = match host {
                Some((h, _)) => HostSpec::parse(&h)?,
                None => HostSpec::Addr(std::net::Ipv4Addr::LOCALHOST.into()),
            };
            let forward = ForwardSpec::parse(
                forward.as_ref().map(|(f, _)| f.as_slice()),
                forward_ports.as_ref().map(|(p, _)| p.as_str()),
                all_ports.is_some(),
            )?;
            listen_ws::check_forward(&forward)?;
            // Headers go to a drt:// forward's signalling server; a TCP
            // target is sent none.
            if let (Some(from), ForwardSpec::One(_)) = (headers_from, &forward) {
                return Err(format!(
                    "{} belongs with a drt:// forward's signalling server; --listen-ws to \
                     host:port sends no request",
                    spelled("headers", from)
                ));
            }
            Role::ListenWs(listen_ws::ListenWsRole {
                port,
                host,
                forward,
                settings: settings(&stun, &headers),
            })
        }
        (Some((peer, _)), None, None, None) => {
            belongs("host", "a listen or a match", from(&host))?;
            belongs("accept", "a park", accept.as_ref().map(|(_, s)| *s))?;
            belongs(
                "forward",
                "a park or a listen",
                forward.as_ref().map(|(_, s)| *s),
            )?;
            belongs("all_ports", "a park or a listen", all_ports.map(|(_, s)| s))?;
            belongs("forward_ports", "a park or a listen", from(&forward_ports))?;
            belongs("signal", "a listen", signal.as_ref().map(|(_, s)| *s))?;
            belongs("capacity", "a match", capacity.as_ref().map(|(_, s)| *s))?;
            belongs("topics", "a match", topics.as_ref().map(|(_, s)| *s))?;
            belongs("kv", "a match", kv.as_ref().map(|(_, s)| *s))?;
            belongs(
                "status_token",
                "a match",
                status_token.as_ref().map(|(_, s)| *s),
            )?;
            belongs(
                "authorized_keys",
                "a park or a listen",
                authorized_keys.as_ref().map(|(_, s)| *s),
            )?;
            belongs("token_file", "a park", from_path(&token_file))?;
            let typed = peer.clone();
            let peer = Peer::parse(&peer)?;
            // A record read from a file here goes as the record: the path
            // names nothing on the relay's machine.
            let destination = match &peer.how {
                peer::How::Record(record) => record
                    .encode()
                    .map_err(|e| format!("the peer's record: {e}"))?,
                _ => typed,
            };
            let maps = ports
                .map(|(list, _)| {
                    list.iter()
                        .map(|m| PortMap::parse(m))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            if peer.service.is_some() && maps.iter().any(|m| m.local.is_none()) {
                return Err("the peer's drt+<service>:// already says what stdio asks for; -p :<remote> says another".into());
            }
            if maps.iter().filter(|m| m.local.is_none()).count() > 1 {
                return Err("stdio can ask for one thing: one -p :<remote>".into());
            }
            let relay = relay
                .map(|(r, _)| Peer::parse(&r).map_err(|e| format!("--relay {e}")))
                .transpose()?;
            let fallback = fallback
                .map(|(r, _)| Peer::parse(&r).map_err(|e| format!("--fallback {e}")))
                .transpose()?;
            if relay.is_some() && fallback.is_some() {
                return Err("--relay and --fallback are one choice: always through the peer, or only when nothing is direct".into());
            }
            command_needs_a_port(&flags.command, &maps)?;
            if let Some((_, from)) = cloudflare {
                let asks = spelled("cloudflare", from);
                if !matches!(peer.how, peer::How::Signal { .. }) {
                    return Err(format!(
                        "{asks} asks a parked peer through its signalling server: \
                         drt://host[:port]/v1/<name>"
                    ));
                }
                if !maps.is_empty()
                    || relay.is_some()
                    || fallback.is_some()
                    || fingerprint.is_some()
                    || peer.service.is_some()
                {
                    return Err(format!(
                        "{asks} asks for a URL and opens no session, so a drt+<service>:// \
                         peer, -p, --relay, --fallback, --fingerprint and a command have \
                         nothing to act on"
                    ));
                }
            }
            Role::Call(CallRole {
                peer,
                destination,
                maps,
                dial: Dial {
                    stun,
                    headers,
                    fingerprint: fingerprint
                        .map(|(f, _)| peer::fingerprint(&f))
                        .transpose()?,
                },
                relay,
                fallback,
                command: flags.command.clone(),
                cloudflare: cloudflare.is_some(),
            })
        }
        (None, None, None, None) if relay.is_some() => {
            // A wss:// relay's label names the destination (§9): a call with
            // no positional.
            belongs("fallback", "a call to a peer", from(&fallback))?;
            belongs("token_file", "a park", from_path(&token_file))?;
            belongs("cloudflare", "a call to a peer", cloudflare.map(|(_, s)| s))?;
            let (relay, _) = relay.expect("checked");
            let relay = Peer::parse(&relay).map_err(|e| format!("--relay {e}"))?;
            if !matches!(relay.how, peer::How::Ws(_)) {
                return Err("--relay through a DRT peer needs the peer to reach; a wss:// relay's label names it".into());
            }
            let maps = ports
                .map(|(list, _)| {
                    list.iter()
                        .map(|m| PortMap::parse(m))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            command_needs_a_port(&flags.command, &maps)?;
            Role::Call(CallRole {
                peer: relay.clone(),
                destination: String::new(),
                maps,
                dial: Dial {
                    stun,
                    headers,
                    fingerprint: None,
                },
                relay: Some(relay),
                fallback: None,
                command: flags.command.clone(),
                cloudflare: false,
            })
        }
        (None, Some((park, _)), None, None) => {
            serving_only("a park")?;
            belongs("host", "a listen or a match", from(&host))?;
            belongs("signal", "a listen", signal.as_ref().map(|(_, s)| *s))?;
            belongs("capacity", "a match", capacity.as_ref().map(|(_, s)| *s))?;
            belongs("topics", "a match", topics.as_ref().map(|(_, s)| *s))?;
            belongs("kv", "a match", kv.as_ref().map(|(_, s)| *s))?;
            belongs(
                "status_token",
                "a match",
                status_token.as_ref().map(|(_, s)| *s),
            )?;
            if relay.is_some() {
                return Err("--relay beside --park (\"answer for me\") is not built yet; a park that cannot use UDP holds a wss:// leg instead (--park wss://…)".into());
            }
            let signalling = Peer::parse(&park).map_err(|e| format!("--park {e}"))?;
            // One token, one place: the file's, or a header's.
            if let Some((_, from)) = &token_file {
                if headers
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case("authorization"))
                {
                    return Err(format!(
                        "{} and an auth or Authorization header both name the token; keep one",
                        spelled("token_file", *from)
                    ));
                }
            }
            let forward = ForwardSpec::parse(
                forward.as_ref().map(|(f, _)| f.as_slice()),
                forward_ports.as_ref().map(|(p, _)| p.as_str()),
                all_ports.is_some(),
            )?;
            let accept = accept
                .map(|(list, _)| {
                    list.iter()
                        .map(|c| Cidr::parse(c).map_err(|e| format!("--accept {e}")))
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose()?
                .unwrap_or_default();
            let pair = pair
                .map(|(allow, _)| park::PairRule::parse(&allow).map_err(|e| format!("--pair {e}")))
                .transpose()?;
            Role::Park(ParkRole {
                signalling,
                forward,
                accept,
                pair,
                cloudflare: cloudflare.is_some(),
                settings: settings(&stun, &headers),
                headers,
                token_file: token_file.map(|(p, _)| p),
                stun,
            })
        }
        (None, None, Some((port, _)), None) => {
            serving_only("a listen")?;
            belongs("cloudflare", "a call or a park", cloudflare.map(|(_, s)| s))?;
            belongs("accept", "a park", accept.as_ref().map(|(_, s)| *s))?;
            belongs("pair", "a park", from(&pair))?;
            belongs("capacity", "a match", capacity.as_ref().map(|(_, s)| *s))?;
            belongs("topics", "a match", topics.as_ref().map(|(_, s)| *s))?;
            belongs("kv", "a match", kv.as_ref().map(|(_, s)| *s))?;
            belongs(
                "status_token",
                "a match",
                status_token.as_ref().map(|(_, s)| *s),
            )?;
            belongs("relay", "a call or a park", from(&relay))?;
            belongs("token_file", "a park", from_path(&token_file))?;
            if let Some(from) = headers_from {
                return Err(format!("{} belongs with a call, a park or a match's callers; a listen sends no request", spelled("headers", from)));
            }
            let host = match host {
                Some((h, _)) => HostSpec::parse(&h)?,
                None => HostSpec::Addr(std::net::Ipv4Addr::LOCALHOST.into()),
            };
            let forward = ForwardSpec::parse(
                forward.as_ref().map(|(f, _)| f.as_slice()),
                forward_ports.as_ref().map(|(p, _)| p.as_str()),
                all_ports.is_some(),
            )?;
            Role::Listen(ListenRole {
                port,
                host,
                forward,
                signal: signal.map(|(p, _)| p),
                settings: settings(&stun, &Vec::new()),
                stun,
            })
        }
        (None, None, None, Some((port, _))) => {
            serving_only("a match")?;
            belongs("cloudflare", "a call or a park", cloudflare.map(|(_, s)| s))?;
            belongs("accept", "a park", accept.as_ref().map(|(_, s)| *s))?;
            belongs("pair", "a park", from(&pair))?;
            belongs("signal", "a listen", signal.as_ref().map(|(_, s)| *s))?;
            belongs(
                "authorized_keys",
                "a park or a listen",
                authorized_keys.as_ref().map(|(_, s)| *s),
            )?;
            belongs("token_file", "a park", from_path(&token_file))?;
            // §2.4: a signalling server carries no session bytes.
            for (key, present) in [
                ("forward", forward.as_ref().map(|(_, s)| *s)),
                ("relay", from(&relay)),
                ("all_ports", all_ports.map(|(_, s)| s)),
                ("forward_ports", from(&forward_ports)),
            ] {
                if let Some(from) = present {
                    return Err(format!("{} is refused with --match: a signalling server carries no session bytes (doc/doc_old/P2P.md §10)", spelled(key, from)));
                }
            }
            let host = match host {
                Some((h, _)) => HostSpec::parse(&h)?,
                None => HostSpec::Addr(std::net::Ipv4Addr::LOCALHOST.into()),
            };
            Role::Match(MatchRole {
                port,
                host,
                capacity: capacity.map(|(c, _)| c).unwrap_or(256),
                topics: topics.map(|(t, _)| t),
                kv: kv.map(|(dir, _)| dir),
                status_token: status_token
                    .map(|(secret, from)| {
                        let what = spelled("status_token", from);
                        StatusToken::parse(&secret.resolve(&what, prompt)?, &what)
                    })
                    .transpose()?,
            })
        }
        _ => {
            return Err(
                "name a peer to call, --park <signalling>, --listen <port>, --listen-ws <port>, \
                 or --match <port>; \
                 or `p2p` in the --config file, which takes the same keys (drt p2p --help)"
                    .into(),
            )
        }
    };
    if !flags.command.is_empty() && !matches!(role, Role::Call(_)) {
        return Err(
            "a command after -- belongs with a call, and this is not one; it runs against the \
             call's -p ports"
                .into(),
        );
    }
    Ok(Resolved {
        role,
        extra_roots,
        extra_roots_key,
    })
}

/// A call's command reaches the far side through a bound port, never
/// stdio: stdio is the command's own, as a terminal client needs it.
fn command_needs_a_port(command: &[String], maps: &[PortMap]) -> Result<(), String> {
    if command.is_empty() {
        return Ok(());
    }
    if maps.iter().any(|m| m.local.is_none()) {
        return Err(
            "with a command after --, stdio is the command's; -p :<remote> has none to ask \
             with. Bind a port for it: -p <local>:<remote>"
                .into(),
        );
    }
    if maps.is_empty() {
        return Err(
            "a command after -- reaches the far side through a port: name one with \
             -p <local>[:<remote>]"
                .into(),
        );
    }
    Ok(())
}

/// The file's `headers` map, then each `--H` over it, a flag replacing the
/// file's header of the same name. `auth` is `Authorization: Bearer`.
///
/// A file header's value is a [`Secret`], read here: a variable, a file, or
/// the terminal. One a flag replaces is never read, so `--H` over a
/// `{"prompt": ..}` header asks nobody.
pub fn headers(
    file: &BTreeMap<String, Secret>,
    flags: &[String],
    prompt: drt_config::secret::Prompter<'_>,
) -> Result<Vec<(String, String)>, String> {
    let canonical = |name: &str| {
        if name.trim().eq_ignore_ascii_case("auth") {
            "authorization".to_string()
        } else {
            name.trim().to_ascii_lowercase()
        }
    };
    let replaced: Vec<String> = flags
        .iter()
        .filter_map(|spec| spec.split_once('=').map(|(name, _)| canonical(name)))
        .collect();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |name: &str, value: &str, how: &str| -> Result<(), String> {
        let (name, value) = if name.eq_ignore_ascii_case("auth") {
            (
                "Authorization".to_string(),
                format!("Bearer {}", value.trim()),
            )
        } else {
            (name.trim().to_string(), value.trim().to_string())
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(format!("{how}: `{name}` is not a header name"));
        }
        if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err(format!(
                "{how}: the value of `{name}` is not a header value"
            ));
        }
        match out
            .iter_mut()
            .find(|(have, _)| have.eq_ignore_ascii_case(&name))
        {
            Some(entry) => *entry = (name, value),
            None => out.push((name, value)),
        }
        Ok(())
    };
    for (name, value) in file {
        if replaced.contains(&canonical(name)) {
            continue;
        }
        let what = format!("commands.p2p.headers.{name}");
        let value = value.resolve(&what, prompt)?;
        put(name, &value, &format!("`{what}` in the config"))?;
    }
    for spec in flags {
        let (name, value) = spec
            .split_once('=')
            .ok_or_else(|| format!("`--H '{spec}'` is not name=value"))?;
        put(name, value, &format!("`--H '{spec}'`"))?;
    }
    Ok(out)
}

/// Carry out a [`Resolved`]: the one match on [`Role`]. `--match` runs a
/// deployment and never returns; the others run on a runtime of their own.
/// The exit status is a call's command's, and 0 otherwise.
pub fn run(args: &Args, config: &RootConfig) -> Result<u8, String> {
    if let Some(peer) = &args.show {
        println!("{}", Peer::parse(peer)?.canonical());
        return Ok(0);
    }
    let resolved = resolve(config, args)?;
    let roots = drt_net::roots::load_roots_named(resolved.extra_roots_key, &resolved.extra_roots)?;
    if let Role::Match(m) = &resolved.role {
        return crate::embedder::get().run_match(m, config).map(|()| 0);
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| format!("a runtime: {e}"))?;
    let outcome = runtime.block_on(async {
        match &resolved.role {
            Role::Call(c) => call::run(c, &roots).await,
            Role::Park(p) => park::run(p, config, &roots).await.map(|()| 0),
            Role::Listen(l) => serve::listen(l, config, &roots).await.map(|()| 0),
            Role::ListenWs(w) => listen_ws::run(w, &roots).await.map(|()| 0),
            Role::Match(_) => unreachable!("dispatched above"),
        }
    });
    // Leaked for the reason every other verb here leaks one: tokio 1.53.1's
    // teardown race (cli.rs's note beside `drt tunnel`).
    std::mem::forget(runtime);
    outcome
}

// depth: `drt tunnel`, as this verb takes it (§9)

/// A `tunnel` block as the `commands.p2p` block it means, with one warning
/// per key naming its replacement. `listen`, the WebSocket to TCP bridge,
/// is `listen_ws` with `host` and `forward`.
pub fn from_tunnel_block(t: &TunnelConfig) -> Result<(P2pConfig, Vec<String>), String> {
    let mut block = P2pConfig::default();
    let mut warnings =
        vec!["`tunnel` in the config is read as `commands.p2p` for one release".to_string()];
    if let Some(claim) = &t.claim {
        if let Some(rest) = claim.strip_prefix("rtc:") {
            warnings.push("`tunnel.claim` with `rtc:` is `p2p.peer`, without the `rtc:`".into());
            block.peer = Some(rest.to_string());
            if let Some(to) = &t.to {
                warnings
                    .push("`tunnel.to` on an `rtc:` claim is `p2p.ports` as [\":<to>\"]".into());
                block.ports = vec![format!(":{to}")];
            }
        } else {
            warnings.push(
                "`tunnel.claim` is `p2p.relay`: the relay's label names the destination".into(),
            );
            block.relay = Some(claim.clone());
        }
        if let Some(bind) = &t.bind {
            let port = bind.rsplit_once(':').map(|(_, p)| p).unwrap_or(bind);
            warnings.push(format!(
                "`tunnel.bind` is `p2p.ports` as [\"{port}\"], on 127.0.0.1"
            ));
            block.ports = vec![port.to_string()];
        }
    }
    if let Some(park) = &t.park {
        warnings.push("`tunnel.park` is `p2p.park`, and `tunnel.to` is `p2p.forward`".into());
        block.park = Some(park.clone());
        block.forward = t.to.clone().map(ForwardTargets::One);
    }
    if let Some(listen) = &t.listen {
        let addr: std::net::SocketAddr = listen.parse().map_err(|_| {
            format!(
                "`tunnel.listen` `{listen}` is not ip:port; it is `p2p.listen_ws` (a port) with \
                 `p2p.host` (an address) now"
            )
        })?;
        warnings.push(format!(
            "`tunnel.listen` is `p2p.listen_ws` {} with `p2p.host` \"{}\", and `tunnel.to` is \
             `p2p.forward`",
            addr.port(),
            addr.ip()
        ));
        block.listen_ws = Some(addr.port());
        block.host = Some(addr.ip().to_string());
        block.forward = t.to.clone().map(ForwardTargets::One);
    }
    block.extra_roots = t.extra_roots.clone();
    block.headers = t
        .headers
        .iter()
        .map(|(name, value)| (name.clone(), Secret::from(value.as_str())))
        .collect();
    Ok((block, warnings))
}

/// What `drt tunnel` was given, as the `drt p2p` command it is now, for the
/// alias to print and run. `None` for a `--listen` that is not `ip:port`
/// (a name), which `drt tunnel` still serves itself.
pub fn from_tunnel(
    mode: &crate::tunnel::Mode,
    resolved: &crate::tunnel::Resolved,
) -> Option<(String, Args)> {
    use crate::tunnel::Mode;
    let mut args = Args {
        extra_root: resolved.extra_roots.clone(),
        header: resolved
            .headers
            .iter()
            .map(|(n, v)| format!("{n}={v}"))
            .collect(),
        ..Args::default()
    };
    let mut words: Vec<String> = vec!["drt".into(), "p2p".into()];
    match mode {
        Mode::Stdio { claim } => {
            args.relay = Some(claim.clone());
            words.extend(["--relay".to_string(), crate::tunnel::shown(claim)]);
        }
        Mode::Local { claim, bind } => {
            let port = bind
                .rsplit_once(':')
                .map(|(_, p)| p)
                .unwrap_or(bind)
                .to_string();
            args.relay = Some(claim.clone());
            args.ports = vec![port.clone()];
            words.extend([
                "--relay".to_string(),
                crate::tunnel::shown(claim),
                "-p".to_string(),
                port,
            ]);
        }
        Mode::Park { park, to } => {
            args.park = Some(park.clone());
            args.forward = vec![to.clone()];
            words.extend([
                "--park".to_string(),
                crate::tunnel::shown(park),
                "--forward".to_string(),
                to.clone(),
            ]);
        }
        Mode::Listen { listen, to } => {
            let addr: std::net::SocketAddr = listen.parse().ok()?;
            args.listen_ws = Some(addr.port());
            args.host = Some(addr.ip().to_string());
            args.forward = vec![to.clone()];
            words.extend([
                "--listen-ws".to_string(),
                addr.port().to_string(),
                "--host".to_string(),
                addr.ip().to_string(),
                "--forward".to_string(),
                to.clone(),
            ]);
        }
        Mode::Rtc { peer, to } => {
            args.peer = Some(peer.clone());
            words.push(if peer.starts_with('{') {
                "<record>".to_string()
            } else {
                peer.clone()
            });
            if to != "ssh" || !peer.starts_with('{') {
                args.ports = vec![format!(":{to}")];
                words.extend(["-p".to_string(), format!(":{to}")]);
            }
        }
    }
    for (n, v) in &resolved.headers {
        words.extend([
            "--H".to_string(),
            format!(
                "{n}={}",
                if n.eq_ignore_ascii_case("authorization") {
                    "…"
                } else {
                    v
                }
            ),
        ]);
    }
    for root in &resolved.extra_roots {
        words.extend(["--extra-root".to_string(), root.display().to_string()]);
    }
    Some((words.join(" "), args))
}

// depth: the `drt p2p` verb

/// Peer-to-peer sessions (doc/doc_old/P2P.md): call a peer, park at a
/// signalling server, listen on a UDP port, or be the signalling
/// server. With no --relay and no --fallback, no machine other than
/// the two ends carries a byte of the session; when no such path
/// exists, this fails and says so. Every flag is also a key of the
/// `commands.p2p` block in --config. A command after -- runs once a
/// call's -p ports are bound, and the call ends when it exits, with
/// its status.
#[derive(clap::Args)]
pub struct Verb {
    #[command(flatten)]
    pub args: Args,
}

/// Run `drt p2p`: the flags over the config's `commands.p2p` block.
pub fn verb(verb: &Verb, config: &RootConfig) -> std::process::ExitCode {
    use std::process::ExitCode;
    match run(&verb.args, config) {
        Ok(status) => ExitCode::from(status),
        Err(e) => {
            eprintln!("drt p2p: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(json: &str) -> RootConfig {
        serde_json::from_str(json).unwrap()
    }

    fn role(config: &RootConfig, args: Args) -> Result<Role, String> {
        resolve(config, &args).map(|r| r.role)
    }

    /// `--listen-ws` takes one target this side fixes; the forwards that
    /// let a caller pick, or name no single target, are refused by name.
    #[test]
    fn listen_ws_takes_one_fixed_forward() {
        let none = cfg("{}");
        let ws = |forward: Vec<&str>| Args {
            listen_ws: Some(6080),
            forward: forward.into_iter().map(String::from).collect(),
            ..Args::default()
        };
        for ok in [
            "10.0.0.5:3389",
            "ssh://10.0.0.5:22",
            "drt://s.example/v1/pc",
        ] {
            assert!(
                matches!(role(&none, ws(vec![ok])), Ok(Role::ListenWs(_))),
                "{ok}"
            );
        }
        for (bad, why) in [
            (vec![""], "must never pick the target"),
            (vec![], "needs a --forward"),
            (vec!["-"], "stdio"),
            (vec!["a:1", "b:2"], "one target"),
        ] {
            let e = role(&none, ws(bad.clone())).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
        let e = role(
            &none,
            Args {
                header: vec!["auth=x".into()],
                ..ws(vec!["10.0.0.5:3389"])
            },
        )
        .unwrap_err();
        assert!(e.contains("sends no request"), "{e}");
        let e = role(
            &none,
            Args {
                listen: Some(5000),
                ..ws(vec!["10.0.0.5:3389"])
            },
        )
        .unwrap_err();
        assert!(e.contains("`--listen-ws`"), "{e}");
    }

    /// A `tunnel.listen` block is the listen-ws role, with a warning.
    #[test]
    fn a_tunnel_listen_block_is_listen_ws() {
        let t = TunnelConfig {
            listen: Some("127.0.0.1:8022".into()),
            to: Some("127.0.0.1:22".into()),
            ..Default::default()
        };
        let (block, warnings) = from_tunnel_block(&t).unwrap();
        assert_eq!(block.listen_ws, Some(8022));
        assert_eq!(block.host.as_deref(), Some("127.0.0.1"));
        assert!(warnings.iter().any(|w| w.contains("p2p.listen_ws")));
        let t = TunnelConfig {
            listen: Some("localhost:8022".into()),
            ..t
        };
        assert!(from_tunnel_block(&t).unwrap_err().contains("not ip:port"));
    }

    #[test]
    fn each_role_is_told_by_its_key_and_two_are_refused_by_name() {
        let none = cfg("{}");
        assert!(matches!(
            role(
                &none,
                Args {
                    peer: Some("drt://s.example/v1/a".into()),
                    ..Args::default()
                }
            ),
            Ok(Role::Call(_))
        ));
        assert!(matches!(
            role(
                &none,
                Args {
                    park: Some("drt://s.example/v1/a".into()),
                    ..Args::default()
                }
            ),
            Ok(Role::Park(_))
        ));
        assert!(matches!(
            role(
                &none,
                Args {
                    listen: Some(5000),
                    ..Args::default()
                }
            ),
            Ok(Role::Listen(_))
        ));
        assert!(matches!(
            role(
                &none,
                Args {
                    match_port: Some(8443),
                    ..Args::default()
                }
            ),
            Ok(Role::Match(_))
        ));
        let e = role(
            &none,
            Args {
                listen: Some(5000),
                park: Some("drt://x/v1/a".into()),
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("`--park`") && e.contains("`--listen`"), "{e}");
        let e = role(&none, Args::default()).unwrap_err();
        assert!(e.contains("--listen <port>"), "{e}");
    }

    #[test]
    fn a_flag_replaces_the_file_key_it_names_and_a_role_conflict_names_both_sources() {
        let file = cfg(
            r#"{"commands":{"p2p":{"listen":5000,"forward":"127.0.0.1:8080","host":"0.0.0.0"}}}"#,
        );
        let Ok(Role::Listen(l)) = role(
            &file,
            Args {
                listen: Some(6000),
                ..Args::default()
            },
        ) else {
            panic!()
        };
        assert_eq!(l.port, 6000);
        assert_eq!(l.host, HostSpec::Addr("0.0.0.0".parse().unwrap()));
        let e = role(
            &file,
            Args {
                peer: Some("drt://x/v1/a".into()),
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(
            e.contains("`commands.p2p.listen` in the config")
                && e.contains("the peer on the command line"),
            "{e}"
        );
    }

    fn no_terminal(what: &str, _: drt_config::secret::Echo) -> Result<String, String> {
        Err(drt_platform::prompt::no_terminal(what))
    }

    fn resolved_with(
        config: &RootConfig,
        args: Args,
        prompt: drt_config::secret::Prompter<'_>,
    ) -> Result<Resolved, String> {
        resolve_with(config, &args, prompt)
    }

    /// The shape the owner proposed (2026-10-31), as it is spelled now: a
    /// `default` every command starts from, the verb's block under
    /// `commands`, headers keyed by name with each value saying where it
    /// comes from, and `forward` a list a caller picks from.
    #[test]
    fn the_proposed_shape_reads_and_resolves_to_a_park() {
        let file = cfg(r#"{
            "default": { "stun": ["stun.l.google.com:19302"] },
            "commands": {
                "p2p": {
                    "park": "drt://match1.aloecraft.org/v1/bpi-drt",
                    "forward": ["127.0.0.1:3389", "ssh://127.0.0.1:22"],
                    "headers": {
                        "auth": "bpi-drt-park",
                        "DRT-Caller-Token": { "prompt": "hidden" },
                        "X-From-Env": { "env": "DRT_TEST_P2P_HEADER" }
                    }
                }
            }
        }"#);
        std::env::set_var("DRT_TEST_P2P_HEADER", "from-env");
        let typed = |what: &str, echo: drt_config::secret::Echo| {
            assert_eq!(what, "commands.p2p.headers.DRT-Caller-Token");
            assert_eq!(echo, drt_config::secret::Echo::Hidden);
            Ok("typed".to_string())
        };
        let Ok(Resolved {
            role: Role::Park(p),
            ..
        }) = resolved_with(&file, Args::default(), &typed)
        else {
            panic!()
        };
        assert_eq!(p.stun, vec!["stun.l.google.com:19302".to_string()]);
        assert!(matches!(&p.forward, ForwardSpec::Many(e) if e.len() == 2));
        let header = |name: &str| {
            p.headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            header("Authorization").as_deref(),
            Some("Bearer bpi-drt-park")
        );
        assert_eq!(header("DRT-Caller-Token").as_deref(), Some("typed"));
        assert_eq!(header("X-From-Env").as_deref(), Some("from-env"));

        // No terminal: refused at once, naming the header.
        let e = resolved_with(&file, Args::default(), &no_terminal).unwrap_err();
        assert!(e.contains("commands.p2p.headers.DRT-Caller-Token"), "{e}");
        assert!(e.contains("no terminal"), "{e}");

        // A flag naming the header replaces it, and nobody is asked.
        let Ok(Resolved {
            role: Role::Park(p),
            ..
        }) = resolved_with(
            &file,
            Args {
                header: vec!["drt-caller-token=from-flag".into()],
                ..Args::default()
            },
            &no_terminal,
        )
        else {
            panic!()
        };
        assert!(p
            .headers
            .iter()
            .any(|(n, v)| n == "drt-caller-token" && v == "from-flag"));
    }

    /// A match's status token: the block's key is a Secret, the flag names
    /// a file and wins; another role naming either is refused by name, and
    /// a short token by its rule.
    #[test]
    fn a_status_token_is_a_secret_in_the_block_and_a_file_on_the_flag() {
        std::env::set_var("DRT_TEST_STATUS_TOKEN", "status-token-from-env");
        let file = cfg(r#"{"commands": {"p2p": {"match": 8443,
            "status_token": {"env": "DRT_TEST_STATUS_TOKEN"}}}}"#);
        let Ok(Role::Match(m)) = role(&file, Args::default()) else {
            panic!()
        };
        assert_eq!(m.status_token.unwrap().0, "status-token-from-env");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "status-token-from-file\n").unwrap();
        let flag = Args {
            status_token_file: Some(path.clone()),
            ..Args::default()
        };
        let Ok(Role::Match(m)) = role(&file, flag) else {
            panic!()
        };
        assert_eq!(m.status_token.as_ref().unwrap().0, "status-token-from-file");
        assert_eq!(format!("{:?}", m.status_token), "Some(StatusToken(..))");

        let e = role(
            &cfg(r#"{"commands": {"p2p": {"listen": 5000, "status_token": "status-token-0123456"}}}"#),
            Args::default(),
        )
        .unwrap_err();
        assert!(
            e.contains("`commands.p2p.status_token` in the config belongs with a match"),
            "{e}"
        );

        let e = role(
            &cfg(r#"{"commands": {"p2p": {"match": 8443, "status_token": "short"}}}"#),
            Args::default(),
        )
        .unwrap_err();
        assert!(e.contains("16 or more"), "{e}");
    }

    /// `default`, then the block, then the flag: each replaces the one
    /// before, whole, per key.
    #[test]
    fn default_then_the_block_then_the_flag() {
        let call = |file: &str, stun: Vec<String>| {
            let Ok(Role::Call(c)) = role(
                &cfg(file),
                Args {
                    peer: Some("drt://s.example/v1/a".into()),
                    stun,
                    ..Args::default()
                },
            ) else {
                panic!("{file}")
            };
            c.dial.stun
        };
        let both = r#"{"default":{"stun":["d:1"]},"commands":{"p2p":{"stun":["b:1"]}}}"#;
        assert_eq!(call(r#"{"default":{"stun":["d:1"]}}"#, vec![]), vec!["d:1"]);
        assert_eq!(call(both, vec![]), vec!["b:1"]);
        assert_eq!(call(both, vec!["f:1".into()]), vec!["f:1"]);

        let r = resolve(
            &cfg(r#"{"default":{"extra_roots":["/ca.pem"]}}"#),
            &Args {
                peer: Some("drt://s.example/v1/a".into()),
                ..Args::default()
            },
        )
        .unwrap();
        assert_eq!(r.extra_roots, vec![PathBuf::from("/ca.pem")]);
        assert_eq!(r.extra_roots_key, "default.extra_roots");
    }

    /// The deprecated top-level `p2p` still reads, as `commands.p2p`; naming
    /// both is refused, since one would silently lose.
    #[test]
    fn the_old_top_level_block_reads_and_two_blocks_are_refused() {
        let old = cfg(r#"{"p2p":{"listen":5000,"forward":"127.0.0.1:8080"}}"#);
        assert!(matches!(role(&old, Args::default()), Ok(Role::Listen(_))));
        for both in [
            r#"{"p2p":{"listen":5000},"commands":{"p2p":{"listen":6000}}}"#,
            r#"{"tunnel":{"park":"wss://r/park/a","to":"127.0.0.1:22"},"commands":{"p2p":{"listen":6000}}}"#,
        ] {
            let e = role(&cfg(both), Args::default()).unwrap_err();
            assert!(
                e.contains("`commands.p2p`") && e.contains("keep one"),
                "{e}"
            );
        }
    }

    #[test]
    fn cloudflare_is_a_parks_or_a_calls_and_opens_no_session() {
        let args = |peer: Option<&str>, park: Option<&str>| Args {
            peer: peer.map(str::to_string),
            park: park.map(str::to_string),
            cloudflare: true,
            ..Args::default()
        };
        let none = cfg("{}");
        let at = Some("drt://s.example/v1/a");
        assert!(matches!(role(&none, args(at, None)), Ok(Role::Call(c)) if c.cloudflare));
        assert!(matches!(role(&none, args(None, at)), Ok(Role::Park(p)) if p.cloudflare));
        let file = cfg(r#"{"commands":{"p2p":{"park":"drt://s.example/v1/a","cloudflare":true}}}"#);
        assert!(matches!(role(&file, Args::default()), Ok(Role::Park(p)) if p.cloudflare));
        for refused in [
            Args {
                ports: vec!["8080".into()],
                ..args(at, None)
            },
            Args {
                relay: Some("drt://r.example/v1/r".into()),
                ..args(at, None)
            },
            Args {
                listen: Some(5000),
                ..args(None, None)
            },
        ] {
            let e = role(&none, refused).unwrap_err();
            assert!(e.contains("`--cloudflare`"), "{e}");
        }
    }

    #[test]
    fn pair_is_a_parks_key_and_parses_to_its_rule() {
        let none = cfg("{}");
        let Ok(Role::Park(p)) = role(
            &none,
            Args {
                park: Some("drt://s.example/v1/a".into()),
                pair: Some("*".into()),
                ..Args::default()
            },
        ) else {
            panic!()
        };
        assert_eq!(p.pair, Some(park::PairRule::AnyHere));
        let file =
            cfg(r#"{"p2p":{"park":"drt://s.example/v1/a","pair":"drt://s.example/v1/room-*"}}"#);
        let Ok(Role::Park(p)) = role(&file, Args::default()) else {
            panic!()
        };
        assert!(matches!(p.pair, Some(park::PairRule::At { .. })));
        let e = role(
            &none,
            Args {
                listen: Some(5000),
                pair: Some("*".into()),
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("`--pair`") && e.contains("a park"), "{e}");
    }

    #[test]
    fn a_command_after_the_peer_needs_a_bound_port_and_a_call() {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            p2p: Args,
        }
        let parsed = Cli::try_parse_from([
            "p2p",
            "drt://x/v1/mypc",
            "-p",
            "13389",
            "--",
            "xfreerdp",
            "/v:localhost:13389",
        ])
        .unwrap()
        .p2p;
        assert_eq!(parsed.command, ["xfreerdp", "/v:localhost:13389"]);
        let none = cfg("{}");
        match role(&none, parsed).unwrap() {
            Role::Call(c) => assert_eq!(c.command, ["xfreerdp", "/v:localhost:13389"]),
            other => panic!("{other:?}"),
        }
        let call = |ports: &[&str]| Args {
            peer: Some("drt://x/v1/mypc".into()),
            ports: ports.iter().map(|p| p.to_string()).collect(),
            command: vec!["true".into()],
            ..Args::default()
        };
        let e = role(&none, call(&[])).unwrap_err();
        assert!(e.contains("through a port"), "{e}");
        let e = role(&none, call(&["13389", ":ssh"])).unwrap_err();
        assert!(e.contains("stdio is the command's"), "{e}");
        let e = role(
            &none,
            Args {
                listen: Some(5000),
                command: vec!["true".into()],
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("belongs with a call"), "{e}");
    }

    #[test]
    fn a_key_from_another_role_is_refused_rather_than_ignored() {
        let none = cfg("{}");
        let e = role(
            &none,
            Args {
                listen: Some(5000),
                fingerprint: Some("SHA256:x".into()),
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("`--fingerprint` belongs with a call"), "{e}");
        let e = role(
            &none,
            Args {
                match_port: Some(1),
                forward: vec!["127.0.0.1:22".into()],
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("carries no session bytes"), "{e}");
        let e = role(
            &none,
            Args {
                peer: Some("drt://x/v1/a".into()),
                signal: Some(0),
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("`--signal` belongs with a listen"), "{e}");
    }

    #[test]
    fn headers_merge_by_name_and_auth_is_a_bearer() {
        let file = cfg(
            r#"{"p2p":{"park":"drt://s.example/v1/a","headers":{"auth":"file-token","X-One":"1"}}}"#,
        );
        let Ok(Role::Park(p)) = role(
            &file,
            Args {
                header: vec!["auth=flag-token".into(), "DRT-Caller-Token=c".into()],
                ..Args::default()
            },
        ) else {
            panic!()
        };
        assert_eq!(
            p.headers,
            vec![
                ("X-One".to_string(), "1".to_string()),
                ("Authorization".to_string(), "Bearer flag-token".to_string()),
                ("DRT-Caller-Token".to_string(), "c".to_string()),
            ]
        );
        let e = role(
            &cfg("{}"),
            Args {
                peer: Some("drt://x/v1/a".into()),
                header: vec!["nope".into()],
                ..Args::default()
            },
        )
        .unwrap_err();
        assert!(e.contains("name=value"), "{e}");
    }

    #[test]
    fn a_tunnel_block_is_read_as_p2p_with_a_warning_per_key() {
        let park = cfg(r#"{"tunnel":{"park":"ws://127.0.0.1:1/park/fp?k=x","to":"127.0.0.1:22"}}"#);
        let Ok(Role::Park(p)) = role(&park, Args::default()) else {
            panic!()
        };
        assert!(matches!(p.signalling.how, peer::How::Ws(_)));
        assert_eq!(p.forward.describe(), "127.0.0.1:22");
        let claim =
            cfg(r#"{"tunnel":{"claim":"ws://127.0.0.1:1/s/fp?k=x","bind":"127.0.0.1:2222"}}"#);
        let Ok(Role::Call(c)) = role(&claim, Args::default()) else {
            panic!()
        };
        assert!(c.relay.is_some());
        assert_eq!(c.maps[0].local, Some(2222));
        let rtc = cfg(r#"{"tunnel":{"claim":"rtc:https://box.example/v1/box/calls","to":"ssh"}}"#);
        let Ok(Role::Call(c)) = role(&rtc, Args::default()) else {
            panic!()
        };
        assert_eq!(
            c.peer.calls_url().as_deref(),
            Some("https://box.example/v1/box/calls")
        );
        assert_eq!(
            c.maps[0].target,
            drt_rtc::caller::Target::Service("ssh".into())
        );
        let bridge = cfg(r#"{"tunnel":{"listen":"127.0.0.1:8022","to":"127.0.0.1:22"}}"#);
        assert!(matches!(
            role(&bridge, Args::default()),
            Ok(Role::ListenWs(_))
        ));
    }
}
