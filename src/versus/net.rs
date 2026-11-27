//! The network side of versus mode: creating a room (one HTTPS request) and a room's
//! WebSocket connection.
//!
//! A connection runs on its own thread with its own small async runtime, so the UI never
//! waits on the network. The app sends [`ClientMsg`]s through a [`Connection`] and gets
//! [`NetEvent`]s back. When the connection drops, the thread reconnects by itself (with
//! the seat token, so a guest keeps its seat), a few times with growing pauses; refusals
//! from the server (unknown room, bad key, seat taken, ...) end it at once.
//!
//! Only HTTPS / WSS, checked against the system's certificates (plain HTTP only for a
//! server on this computer, for testing). Messages from the server are size-limited and
//! checked in full (see [`ServerMsg::parse`]) before the app sees them.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::{self, Message, protocol::WebSocketConfig};

use super::protocol::{Auth, ClientMsg, CreateRequest, Created, ServerMsg, Settings, VERSION, You};
use super::{LinkKind, parse_link, socket_url};

/// The largest message accepted from the server (a state is a few KiB).
const MAX_MESSAGE: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(25);
/// Pauses before reconnecting, in order; after the last the connection is given up.
const BACKOFF_SECS: [u64; 6] = [1, 2, 4, 8, 15, 30];

/// What the connection tells the app.
#[derive(Clone, Debug, PartialEq)]
pub enum NetEvent {
    /// The server accepted the hello. `token`: a guest's new seat token.
    Welcome {
        you: You,
        token: Option<String>,
    },
    State(Box<super::protocol::State>),
    /// A refused request; the connection stays.
    Error(String),
    /// The connection dropped and is being made again (attempt number).
    Reconnecting(usize),
    /// The connection is over for good, and why.
    Ended(String),
}

enum Outgoing {
    Msg(ClientMsg),
    Stop,
}

/// Sends to a room's connection. Dropping every clone stops it.
#[derive(Clone)]
pub struct Connection {
    tx: UnboundedSender<Outgoing>,
}

impl Connection {
    pub fn send(&self, msg: ClientMsg) {
        let _ = self.tx.send(Outgoing::Msg(msg));
    }

    /// Closes the connection (after sending what was queued).
    pub fn stop(&self) {
        let _ = self.tx.send(Outgoing::Stop);
    }
}

impl PartialEq for Connection {
    fn eq(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connection")
    }
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| format!("No certificates to check the server with: {e}"))?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

// ---------------------------------------------------------------------------------------
// Creating a room

/// Creates a room on `origin` (from `super::server_origin`). Blocking: call it off the UI
/// thread. Checks the answer before returning it.
pub fn create_room(origin: &str, name: &str, settings: &Settings) -> Result<Created, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(origin.starts_with("https://"))
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let body = serde_json::to_string(&CreateRequest {
        v: VERSION,
        name,
        settings,
    })
    .map_err(|e| e.to_string())?;
    let mut response = agent
        .post(&format!("{origin}/v1/rooms"))
        .header("Content-Type", "application/json")
        .send(body)
        .map_err(|e| format!("The versus server could not be reached: {e}"))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(16 * 1024)
        .read_to_string()
        .map_err(|e| format!("The server's answer could not be read: {e}"))?;
    if status != 201 {
        let why = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error")?.as_str().map(str::to_string))
            .map(|e| {
                e.chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect::<String>()
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("The server refused to create the room: {why}"));
    }
    let created: Created = serde_json::from_str(&text)
        .map_err(|_| "The server sent a malformed answer.".to_string())?;
    let join = parse_link(&created.join, origin);
    let watch = parse_link(&created.watch, origin);
    let token_ok =
        created.token.len() == 32 && created.token.bytes().all(|b| b.is_ascii_hexdigit());
    match (join, watch) {
        (Ok(j), Ok(w))
            if created.v == VERSION
                && token_ok
                && j.kind == LinkKind::Join
                && w.kind == LinkKind::Watch
                && j.room == created.room
                && w.room == created.room =>
        {
            Ok(created)
        }
        _ => Err("The server sent a malformed answer.".into()),
    }
}

// ---------------------------------------------------------------------------------------
// The room connection

/// Connects to `room` on `origin` as `auth` (with a display name), on a thread of its own.
pub fn connect(
    origin: String,
    room: String,
    auth: Auth,
    name: Option<String>,
) -> (Connection, UnboundedReceiver<NetEvent>) {
    let (tx, rx) = unbounded_channel();
    let (events_tx, events_rx) = unbounded_channel();
    std::thread::Builder::new()
        .name("versus".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    let _ = events_tx.send(NetEvent::Ended(format!("Could not start: {e}")));
                    return;
                }
            };
            runtime.block_on(run(socket_url(&origin, &room), auth, name, rx, events_tx));
        })
        .ok();
    (Connection { tx }, events_rx)
}

/// How one connection ended.
enum Over {
    /// The app asked to stop.
    Stopped,
    /// For good, and why.
    Fatal(String),
    /// Dropped: worth connecting again.
    Dropped,
}

async fn run(
    url: String,
    mut auth: Auth,
    name: Option<String>,
    mut rx: UnboundedReceiver<Outgoing>,
    events: UnboundedSender<NetEvent>,
) {
    let tls = match tls_config() {
        Ok(t) => t,
        Err(e) => {
            let _ = events.send(NetEvent::Ended(e));
            return;
        }
    };
    let mut attempt = 0;
    loop {
        match once(&url, &tls, &mut auth, &name, &mut rx, &events, &mut attempt).await {
            Over::Stopped => return,
            Over::Fatal(why) => {
                let _ = events.send(NetEvent::Ended(why));
                return;
            }
            Over::Dropped => {
                let Some(&pause) = BACKOFF_SECS.get(attempt) else {
                    let _ = events.send(NetEvent::Ended(
                        "Lost the connection to the versus server.".into(),
                    ));
                    return;
                };
                attempt += 1;
                let _ = events.send(NetEvent::Reconnecting(attempt));
                // Wait, but stop at once if the app asks to.
                let sleep = tokio::time::sleep(Duration::from_secs(pause));
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        out = rx.recv() => match out {
                            None | Some(Outgoing::Stop) => return,
                            // Requests made while disconnected are dropped: the server's
                            // next state is what counts.
                            Some(Outgoing::Msg(_)) => {}
                        },
                    }
                }
            }
        }
    }
}

/// Why the server closed the connection, for people; `None` when it is worth trying
/// again.
fn close_reason(code: u16) -> Option<&'static str> {
    Some(match code {
        1000 => "The room has ended.",
        1008 => "The server refused a message from this app.",
        4001 => "The link or seat is no longer valid.",
        4002 => "Someone already joined this room.",
        4003 => "This seat connected from somewhere else.",
        4004 => "The versus server speaks another version: update Recvrve.",
        4005 => "The room is full.",
        _ => return None,
    })
}

async fn once(
    url: &str,
    tls: &Arc<rustls::ClientConfig>,
    auth: &mut Auth,
    name: &Option<String>,
    rx: &mut UnboundedReceiver<Outgoing>,
    events: &UnboundedSender<NetEvent>,
    attempt: &mut usize,
) -> Over {
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let connector = if url.starts_with("wss://") {
        tokio_tungstenite::Connector::Rustls(tls.clone())
    } else {
        tokio_tungstenite::Connector::Plain
    };
    let connecting =
        tokio_tungstenite::connect_async_tls_with_config(url, Some(config), true, Some(connector));
    let mut ws = match tokio::time::timeout(TIMEOUT, connecting).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(tungstenite::Error::Http(response))) => {
            return match response.status().as_u16() {
                404 => Over::Fatal("This room doesn't exist or has ended.".into()),
                429 => Over::Fatal("Too many connections from here; try again in a minute.".into()),
                503 => Over::Fatal("The room is full.".into()),
                _ => Over::Dropped,
            };
        }
        Ok(Err(tungstenite::Error::Tls(e))) => {
            return Over::Fatal(format!("The server's certificate was refused: {e}"));
        }
        _ => return Over::Dropped,
    };
    let hello = ClientMsg::Hello {
        v: VERSION,
        auth: auth.clone(),
        name: name.clone(),
    };
    let Ok(text) = serde_json::to_string(&hello) else {
        return Over::Fatal("Could not write the hello.".into());
    };
    if ws.send(Message::text(text)).await.is_err() {
        return Over::Dropped;
    }
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await;
    loop {
        tokio::select! {
            incoming = ws.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if text.as_str() == "pong" {
                        continue;
                    }
                    match ServerMsg::parse(text.as_str()) {
                        Ok(ServerMsg::Welcome { you, token, .. }) => {
                            *attempt = 0;
                            // A guest's seat token replaces the join key, so reconnecting
                            // keeps the seat (the join key only works once).
                            if let Some(t) = &token {
                                *auth = Auth::Seat(t.clone());
                            }
                            let _ = events.send(NetEvent::Welcome { you, token });
                        }
                        Ok(ServerMsg::State(state)) => {
                            let _ = events.send(NetEvent::State(state));
                        }
                        Ok(ServerMsg::Error { message, .. }) => {
                            let _ = events.send(NetEvent::Error(message));
                        }
                        Err(why) => {
                            let _ = ws.close(None).await;
                            return Over::Fatal(format!("The versus server sent something invalid: {why}."));
                        }
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    let code = frame.as_ref().map_or(1005, |f| u16::from(f.code));
                    return close_reason(code).map_or(Over::Dropped, |why| Over::Fatal(why.into()));
                }
                // Pings are answered by the library; nothing else is expected.
                Some(Ok(_)) => {}
                Some(Err(tungstenite::Error::Capacity(_))) => {
                    return Over::Fatal("The versus server sent a message that is too large.".into());
                }
                Some(Err(_)) | None => return Over::Dropped,
            },
            out = rx.recv() => match out {
                Some(Outgoing::Msg(msg)) => {
                    let Ok(text) = serde_json::to_string(&msg) else { continue };
                    if ws.send(Message::text(text)).await.is_err() {
                        return Over::Dropped;
                    }
                }
                None | Some(Outgoing::Stop) => {
                    let _ = ws.close(None).await;
                    return Over::Stopped;
                }
            },
            _ = ping.tick() => {
                if ws.send(Message::text("ping")).await.is_err() {
                    return Over::Dropped;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::protocol::{Phase, Seat, State};
    use super::*;

    /// Waits for the next event, at most 10 seconds.
    fn next(rx: &mut UnboundedReceiver<NetEvent>) -> NetEvent {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match rx.try_recv() {
                Ok(e) => return e,
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => panic!("no event: {e}"),
            }
        }
    }

    fn state_where(rx: &mut UnboundedReceiver<NetEvent>, ok: impl Fn(&State) -> bool) -> State {
        loop {
            match next(rx) {
                NetEvent::State(s) if ok(&s) => return *s,
                NetEvent::Ended(why) => panic!("ended: {why}"),
                _ => {}
            }
        }
    }

    /// Against a running server (see server/README.md):
    /// `VERSUS_URL=http://127.0.0.1:8787 cargo test versus::net -- --ignored`
    #[test]
    #[ignore]
    fn a_draft_against_a_running_server() {
        let origin = std::env::var("VERSUS_URL").expect("VERSUS_URL");
        let origin = super::super::server_origin(&origin).unwrap();
        let settings = Settings {
            games: 2,
            ..Settings::default()
        };
        let created = create_room(&origin, "Alice", &settings).unwrap();
        let (host, mut host_rx) = connect(
            origin.clone(),
            created.room.clone(),
            Auth::Seat(created.token.clone()),
            None,
        );
        assert!(matches!(
            next(&mut host_rx),
            NetEvent::Welcome {
                you: You::Host,
                token: None
            }
        ));
        let link = parse_link(&created.join, &origin).unwrap();
        let (guest, mut guest_rx) = connect(
            origin.clone(),
            link.room.clone(),
            Auth::Join(link.key.clone()),
            Some("Bob\u{202E}".into()),
        );
        match next(&mut guest_rx) {
            NetEvent::Welcome {
                you: You::Guest,
                token: Some(t),
            } => assert_eq!(t.len(), 32),
            other => panic!("{other:?}"),
        }
        let s = state_where(&mut host_rx, |s| s.players.guest.is_some());
        assert_eq!(s.players.guest.unwrap().name, "Bob");
        host.send(ClientMsg::Ready { ready: true });
        guest.send(ClientMsg::Ready { ready: true });
        state_where(&mut host_rx, |s| s.phase == Phase::Draft);
        // Out of turn: refused, with a message.
        guest.send(ClientMsg::Act {
            step: 0,
            champion: Some("Ahri".into()),
        });
        loop {
            if let NetEvent::Error(m) = next(&mut guest_rx) {
                assert!(m.contains("turn"));
                break;
            }
        }
        host.send(ClientMsg::Act {
            step: 0,
            champion: Some("Ahri".into()),
        });
        let s = state_where(&mut guest_rx, |s| s.actions.len() == 1);
        assert_eq!(s.turn(), Some((1, Seat::Guest)));
        // Leaving ends it for both.
        host.send(ClientMsg::Leave);
        loop {
            if let NetEvent::Ended(why) = next(&mut guest_rx) {
                assert!(why.contains("ended"), "{why}");
                break;
            }
        }
        // A used join key is refused for good.
        let (_late, mut late_rx) = connect(origin, link.room, Auth::Join(link.key), None);
        loop {
            if let NetEvent::Ended(why) = next(&mut late_rx) {
                assert!(
                    why.contains("doesn't exist") || why.contains("ended"),
                    "{why}"
                );
                break;
            }
        }
    }
}
