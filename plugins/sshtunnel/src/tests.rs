//! A stand-in service on this machine: it lets anybody in, prints an
//! address, and hands connections over, as the real ones do.

use super::*;
use russh::server::{self, Auth, Server as _};
use russh::{Channel, ChannelId};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;

const ADDRESS: &str = "Help is at https://docs.example.test\r\n\
                       https://abc-1.free.example.test and more\r\n";

/// What a caller sends, as the service passes it on.
const PING: &[u8] = b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nping\r\n0\r\n\r\n";
/// The same as the port on this machine gets it.
const PINGED: &[u8] = b"POST / HTTP/1.1\r\nContent-Length: 4\r\n\r\nping";

/// What the stand-in prints, and whether it hangs up after that.
#[derive(Clone)]
struct StandIn {
    prints: &'static str,
    hangs_up: bool,
    /// Hands over one connection, which sends [`PING`], and reports the
    /// answer here.
    answered: Arc<Mutex<Option<tokio::sync::oneshot::Sender<String>>>>,
}

impl server::Server for StandIn {
    type Handler = Self;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
        self.clone()
    }
}

impl server::Handler for StandIn {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        _: &str,
        _: &mut u32,
        session: &mut server::Session,
    ) -> Result<bool, Self::Error> {
        let handle = session.handle();
        let Some(answered) = lock(&self.answered).take() else {
            return Ok(true);
        };
        tokio::spawn(async move {
            let channel = handle
                .channel_open_forwarded_tcpip("localhost", 80, "192.0.2.1", 5)
                .await
                .unwrap();
            let mut stream = channel.into_stream();
            stream.write_all(PING).await.unwrap();
            let mut got = [0; 4];
            stream.read_exact(&mut got).await.unwrap();
            let _ = answered.send(String::from_utf8_lossy(&got).into());
        });
        Ok(true)
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        session.data(channel, self.prints.as_bytes().to_vec())?;
        if self.hangs_up {
            session.close(channel)?;
        }
        Ok(())
    }
}

/// Starts the stand-in and says how to reach it, and the key it shows.
async fn service(prints: &'static str, hangs_up: bool) -> (Service, String, Answer) {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let shown = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let config = Arc::new(server::Config {
        keys: vec![key],
        ..Default::default()
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tell, answer) = tokio::sync::oneshot::channel();
    let mut stand_in = StandIn {
        prints,
        hangs_up,
        answered: Arc::new(Mutex::new(Some(tell))),
    };
    tokio::spawn(async move { stand_in.run_on_socket(config, &listener).await });
    let service = Service {
        name: "stand-in",
        host: "127.0.0.1",
        port,
        user: "anybody",
        forward: ("localhost", 80),
        keys: &[],
        domain: "free.example.test",
    };
    (service, shown, answer)
}

type Answer = tokio::sync::oneshot::Receiver<String>;

fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

/// A server on this machine that answers [`PINGED`] with `pong`.
async fn local_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut got = [0; PINGED.len()];
        s.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, PINGED);
        s.write_all(b"pong").await.unwrap();
    });
    port
}

#[test]
fn a_tunnel_has_the_printed_address_and_leads_to_the_port() {
    run(async {
        let (service, key, answer) = service(ADDRESS, false).await;
        let tunnel = Tunnel::start(service, local_port().await, vec![key])
            .await
            .unwrap();
        assert_eq!(tunnel.url(), "https://abc-1.free.example.test");
        assert_eq!(answer.await.unwrap(), "pong");
        assert_eq!(tunnel.streams.load(Ordering::Relaxed), 1);
        assert!(tunnel.up());
    });
}

#[test]
fn a_service_that_ends_the_session_leaves_the_tunnel_down() {
    run(async {
        let (service, key, _answer) = service(ADDRESS, true).await;
        let tunnel = Tunnel::start(service, 1, vec![key]).await.unwrap();
        for _ in 0..100 {
            if !tunnel.up() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still up");
    });
}

#[test]
fn no_address_is_an_error_with_what_the_service_said() {
    run(async {
        let (service, key, _answer) = service("Too many tunnels\r\n", true).await;
        let e = Tunnel::start(service, 1, vec![key]).await.err().unwrap();
        assert!(e.contains("Too many tunnels"), "{e}");
    });
}

#[test]
fn another_host_key_is_refused_by_name() {
    run(async {
        let (service, key, _answer) = service(ADDRESS, false).await;
        let e = Tunnel::start(service, 1, vec!["SHA256:other".into()])
            .await
            .err()
            .unwrap();
        assert!(e.contains(&key) && e.contains("not its own"), "{e}");
    });
}

#[test]
fn only_an_address_under_the_services_domain_counts() {
    let find = |text| address(text, "free.link");
    assert_eq!(
        find("https://a-1.run.free.link"),
        Some("https://a-1.run.free.link".into())
    );
    assert_eq!(
        find("x https://a.free.link/path."),
        Some("https://a.free.link".into())
    );
    assert_eq!(
        find("https://b.test https://a.free.link"),
        Some("https://a.free.link".into())
    );
    assert_eq!(find("https://free.link"), None);
    assert_eq!(find("https://notfree.link"), None);
    assert_eq!(find("http://a.free.link"), None);
    assert_eq!(find("https://a.free.link.evil.test"), None);
}

fn scope(json: &str) -> Scope {
    let v: serde_json::Value = serde_json::from_str(json).unwrap();
    Scope(rmpv::ext::to_value(v).unwrap())
}

#[test]
fn a_scope_names_ports_and_may_name_services_and_keys() {
    let a = Allowed::parse(Some(&scope(r#"{"ports":[8080]}"#))).unwrap();
    assert_eq!(a.services, ["pinggy", "localhost.run"]);
    assert_eq!(a.max_open, MAX_OPEN_DEFAULT);
    assert_eq!(a.keys(&SERVICES[0]), SERVICES[0].keys);
    let a = Allowed::parse(Some(&scope(
        r#"{"ports":[1,2],"services":["pinggy"],"max_open":2,"host_keys":{"pinggy":["SHA256:x"]}}"#,
    )))
    .unwrap();
    assert_eq!((a.ports.len(), a.max_open), (2, 2));
    assert_eq!(a.services, ["pinggy"]);
    assert_eq!(a.keys(&SERVICES[0]), ["SHA256:x"]);
}

#[test]
fn a_scope_that_says_something_else_is_refused() {
    for bad in [
        r#"{}"#,
        r#"{"ports":[]}"#,
        r#"{"ports":[0]}"#,
        r#"{"ports":"8080"}"#,
        r#"{"ports":[8080],"services":["ngrok"]}"#,
        r#"{"ports":[8080],"services":[]}"#,
        r#"{"ports":[8080],"max_open":0}"#,
        r#"{"ports":[8080],"host_keys":{"pinggy":["x"]}}"#,
        r#"{"ports":[8080],"host_keys":{"other":["SHA256:x"]}}"#,
        r#"{"ports":[8080],"host":"x"}"#,
    ] {
        assert!(Allowed::parse(Some(&scope(bad))).is_err(), "{bad}");
    }
    assert!(Allowed::parse(None).is_err());
}

#[test]
fn open_refuses_what_the_scope_does_not_allow_before_connecting() {
    let c = wire(Some(&scope(r#"{"ports":[8080],"services":["pinggy"]}"#))).unwrap();
    for (service, port, why) in [
        ("pinggy", 22u64, "port 22 is not in"),
        ("localhost.run", 8080, "localhost.run is not in"),
        ("ngrok", 8080, "'pinggy' or 'localhost.run'"),
    ] {
        let args = map(vec![("service", service.into()), ("port", port.into())]);
        let e = pollster::block_on(c.call("sshtunnel/open", Some(args), None)).unwrap_err();
        assert!(e.detail.contains(why), "{}", e.detail);
    }
}
