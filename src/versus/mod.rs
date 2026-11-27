//! Versus mode: two players draft against each other through the versus server
//! (`server/`, protocol in `protocol/PROTOCOL.md`); spectators can watch. Each client adds
//! the drafted lines to its own tree.
//!
//! - [`protocol`]: the messages, and the checks every server message passes.
//! - [`net`]: creating rooms (HTTPS) and the room connection (a WebSocket on its own
//!   thread, reconnecting on its own).
//! - this module: links, the server address, and turning server states into tree lines,
//!   fearless locks and role tags.

pub mod net;
pub mod protocol;

use crate::champions::{CHAMPIONS, value_of};
use crate::draft::{Action, DRAFT_ORDER};
use crate::fearless::{Fearless, HALF, MAX_GAME, Mode, SLOTS};
use crate::tree::{EMPTY, NO_BAN};
use protocol::{FearlessMode, GameRecord, Phase, Seat, State};

/// The server the app uses unless changed in the Versus window.
pub const DEFAULT_SERVER: &str = "https://odparova.cc";

/// The app value of a champion key.
pub fn value_of_key(key: &str) -> Option<u8> {
    CHAMPIONS.iter().position(|c| c.key == key).map(value_of)
}

/// The key of a champion value.
pub fn key_of(value: u8) -> Option<&'static str> {
    crate::champions::by_value(value).map(|c| c.key)
}

/// The app values of a game's actions: a no ban is `NO_BAN` (or `EMPTY` at a pick, which
/// only a server out of champions sends).
pub fn line_values(actions: &[Option<String>]) -> Vec<u8> {
    actions
        .iter()
        .zip(DRAFT_ORDER.iter())
        .map(|(a, step)| match a {
            Some(key) => value_of_key(key).unwrap_or(EMPTY),
            None if step.action == Action::Ban => NO_BAN,
            None => EMPTY,
        })
        .collect()
}

/// The fearless locks the tree should show for the series in `state`: the game being
/// played (or, between games, the next one), with the earlier games' picks. In each
/// stored game, the first half holds the picks of the player who is blue *now*, so soft
/// fearless locks the right side. `None` without fearless.
pub fn fearless_for(state: &State) -> Option<Fearless> {
    let mode = match state.fearless {
        FearlessMode::Off => return None,
        FearlessMode::Hard => Mode::Hard,
        FearlessMode::Soft => Mode::Soft,
    };
    let game = match state.phase {
        Phase::Done => state.game + 1,
        _ => state.game,
    }
    .min(state.games)
    .min(MAX_GAME);
    let mut f = Fearless {
        game,
        mode,
        ..Fearless::default()
    };
    for (row, g) in f
        .rows
        .iter_mut()
        .zip(state.history.iter())
        .take(usize::from(game) - 1)
    {
        for (half, seat) in [(0, state.sides.blue), (HALF, state.sides.red)] {
            for (i, key) in State::picks_of(g, seat).iter().take(HALF).enumerate() {
                row[half + i] = value_of_key(key).unwrap_or(0);
            }
        }
    }
    debug_assert!(f.rows.iter().all(|r| r.len() == SLOTS));
    Some(f)
}

/// The role tags of a finished game's picks: per draft step, the tag mask its pick gets.
pub fn role_tags(game: &GameRecord) -> Vec<(usize, u8)> {
    let Some(roles) = &game.roles else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for seat in [Seat::Host, Seat::Guest] {
        let steps = DRAFT_ORDER
            .iter()
            .enumerate()
            .filter(|(_, s)| s.action == Action::Pick && game.sides.seat(s.team) == seat)
            .map(|(i, _)| i);
        for (step, role) in steps.zip(roles.get(seat).iter()) {
            out.push((step, role.app().bit()));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// A room the app is in

/// Where a session's connection stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Connecting,
    Live,
    /// Connecting again (attempt number).
    Reconnecting(usize),
    /// Over, and why.
    Ended(String),
}

/// The room this window is in: as a player or a spectator.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub origin: String,
    pub room: String,
    /// Who the app is in the room (until the server's welcome: who it asked to be).
    pub you: protocol::You,
    pub conn: net::Connection,
    pub status: Status,
    /// The room's last state, and when it came (for counting down its timer).
    pub state: Option<State>,
    pub state_at: std::time::Instant,
    /// The links to share (only the room's creator gets them).
    pub links: Option<(String, String)>,
    /// The tab the drafted lines go into; it can't be left while the room is live.
    pub tab: u64,
    /// The game and number of actions last put into the tree.
    pub applied: Option<(u8, usize)>,
    /// Finished games whose role tags are in the tree.
    pub roles_applied: usize,
}

impl Session {
    pub fn seat(&self) -> Option<Seat> {
        self.you.seat()
    }

    /// Whether the room still runs (connected or reconnecting).
    pub fn live(&self) -> bool {
        !matches!(self.status, Status::Ended(_))
    }

    /// The state, while the room runs.
    pub fn live_state(&self) -> Option<&State> {
        self.state.as_ref().filter(|_| self.live())
    }

    /// Whether grid clicks go to the room: a player, in the draft.
    pub fn takes_picks(&self) -> bool {
        self.seat().is_some() && self.live_state().is_some_and(|s| s.phase == Phase::Draft)
    }

    /// Time left on the current timer, counted down since the state came.
    pub fn remaining(&self) -> Option<std::time::Duration> {
        let ms = self.live_state()?.remaining_ms?;
        Some(std::time::Duration::from_millis(ms).saturating_sub(self.state_at.elapsed()))
    }

    /// A player's name, or "Blue" / "Red" without one.
    pub fn name_of(&self, seat: Seat) -> String {
        let Some(state) = &self.state else {
            return String::new();
        };
        let side = state.sides.side_of(seat);
        match state.players.get(seat) {
            Some(p) if !p.name.is_empty() => p.name.clone(),
            _ => side.label().to_string(),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Links and the server address

/// Room ids and keys use this alphabet (see the protocol).
const ALPHABET: &str = "abcdefghijkmnpqrstuvwxyz23456789";

fn is_code(text: &str, len: usize) -> bool {
    text.len() == len && text.chars().all(|c| ALPHABET.contains(c))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Join,
    Watch,
}

/// A join or watch link, taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub kind: LinkKind,
    pub room: String,
    pub key: String,
}

/// Reads a link: `https://<server>/join/<room>-<key>` (or `/watch/`), the same with
/// `recvrve://join/...`, or just `<room>-<key>` (a join link). A web link must be for
/// `server`, so a link can't send the app to another server than the one set.
pub fn parse_link(text: &str, server: &str) -> Result<Link, String> {
    let text = text.trim();
    let (kind, code) = if let Some(rest) = text.strip_prefix("recvrve://") {
        split_kind(rest).ok_or("Not a Recvrve link.")?
    } else if text.starts_with("https://") || text.starts_with("http://") {
        let after_scheme = text.split_once("://").map_or("", |x| x.1);
        let (host, path) = after_scheme.split_once('/').unwrap_or((after_scheme, ""));
        let origin = &text[..text.len() - after_scheme.len() + host.len()];
        if !origin.eq_ignore_ascii_case(server) {
            return Err(format!(
                "This link is for another server ({host}). To use it, set the server to it under Server in the Versus window."
            ));
        }
        split_kind(path).ok_or("Not a join or watch link.")?
    } else {
        (LinkKind::Join, text)
    };
    let code = code.trim_end_matches('/');
    let (room, key) = code
        .split_once('-')
        .ok_or("The link's code is incomplete.")?;
    if !is_code(room, 10) || !is_code(key, 16) {
        return Err("The link's code is malformed.".into());
    }
    Ok(Link {
        kind,
        room: room.to_string(),
        key: key.to_string(),
    })
}

fn split_kind(path: &str) -> Option<(LinkKind, &str)> {
    if let Some(code) = path.strip_prefix("join/") {
        Some((LinkKind::Join, code))
    } else {
        path.strip_prefix("watch/")
            .map(|code| (LinkKind::Watch, code))
    }
}

/// The server address in its one accepted form: `https://host[:port]`, or `http://` for
/// this computer only (localhost, 127.0.0.1), for testing. No path.
pub fn server_origin(text: &str) -> Result<String, String> {
    let text = text.trim().trim_end_matches('/');
    let (scheme, rest) = text
        .split_once("://")
        .ok_or("The server needs https:// in front.")?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => {
            (h, Some(p))
        }
        _ => (rest, None),
    };
    let valid_host = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !valid_host {
        return Err("The server must be a plain address like https://odparova.cc.".into());
    }
    let local = host == "localhost" || host == "127.0.0.1";
    match scheme.to_ascii_lowercase().as_str() {
        "https" => {}
        "http" if local => {}
        "http" => return Err("Only https:// servers (http:// on this computer only).".into()),
        _ => return Err("The server needs https:// in front.".into()),
    }
    let host = host.to_ascii_lowercase();
    Ok(match port {
        Some(p) => format!("{}://{host}:{p}", scheme.to_ascii_lowercase()),
        None => format!("{}://{host}", scheme.to_ascii_lowercase()),
    })
}

/// The WebSocket address of a room on `origin` (from [`server_origin`]).
pub fn socket_url(origin: &str, room: &str) -> String {
    let ws = if let Some(rest) = origin.strip_prefix("https://") {
        format!("wss://{rest}")
    } else {
        format!("ws://{}", origin.trim_start_matches("http://"))
    };
    format!("{ws}/v1/rooms/{room}/ws")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_data_matches_the_app() {
        // protocol/champions.json lists the keys in value order, as the server reads them.
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/protocol/champions.json");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let keys: Vec<&str> = file["champions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k.as_str().unwrap())
            .collect();
        let ours: Vec<&str> = CHAMPIONS.iter().map(|c| c.key).collect();
        assert_eq!(
            keys, ours,
            "protocol/champions.json is out of date: list the keys of src/champions.rs in order, then redeploy the server"
        );
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/protocol/draft_order.json");
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let steps = file["steps"].as_array().unwrap();
        assert_eq!(steps.len(), DRAFT_ORDER.len());
        for (s, ours) in steps.iter().zip(DRAFT_ORDER.iter()) {
            assert_eq!(s[0].as_str().unwrap(), ours.team.class());
            assert_eq!(s[1].as_str().unwrap(), ours.action.class());
            assert_eq!(s[2].as_u64().unwrap(), u64::from(ours.number));
        }
    }

    #[test]
    fn links() {
        let s = DEFAULT_SERVER;
        let join = Link {
            kind: LinkKind::Join,
            room: "abcdefghij".into(),
            key: "abcdefghijkmnpqr".into(),
        };
        assert_eq!(
            parse_link("https://odparova.cc/join/abcdefghij-abcdefghijkmnpqr", s),
            Ok(join.clone())
        );
        assert_eq!(
            parse_link(" recvrve://join/abcdefghij-abcdefghijkmnpqr/ ", s),
            Ok(join.clone())
        );
        assert_eq!(parse_link("abcdefghij-abcdefghijkmnpqr", s), Ok(join));
        assert_eq!(
            parse_link("https://ODPAROVA.cc/watch/abcdefghij-abcdefghijkmnpqr", s)
                .unwrap()
                .kind,
            LinkKind::Watch
        );
        for bad in [
            "https://evil.example/join/abcdefghij-abcdefghijkmnpqr",
            "https://odparova.cc.evil.example/join/abcdefghij-abcdefghijkmnpqr",
            "https://odparova.cc/other/abcdefghij-abcdefghijkmnpqr",
            "recvrve://join/abcdefghi0-abcdefghijkmnpqr",
            "recvrve://join/abcdefghij-short",
            "recvrve://join/abcdefghij",
            "javascript:alert(1)",
        ] {
            assert!(parse_link(bad, s).is_err(), "{bad}");
        }
    }

    #[test]
    fn server_addresses() {
        assert_eq!(
            server_origin("https://odparova.cc/").unwrap(),
            "https://odparova.cc"
        );
        assert_eq!(
            server_origin("HTTPS://Example.com:8443").unwrap(),
            "https://example.com:8443"
        );
        assert_eq!(
            server_origin("http://127.0.0.1:8787").unwrap(),
            "http://127.0.0.1:8787"
        );
        for bad in [
            "odparova.cc",
            "http://odparova.cc",
            "ftp://odparova.cc",
            "https://odparova.cc/path",
            "https://user@odparova.cc",
            "https://",
        ] {
            assert!(server_origin(bad).is_err(), "{bad}");
        }
        assert_eq!(
            socket_url("https://odparova.cc", "r"),
            "wss://odparova.cc/v1/rooms/r/ws"
        );
        assert_eq!(
            socket_url("http://127.0.0.1:8787", "r"),
            "ws://127.0.0.1:8787/v1/rooms/r/ws"
        );
    }

    #[test]
    fn values_fearless_and_roles() {
        assert_eq!(
            line_values(&[Some("Alistar".into()), None]),
            vec![crate::champions::FIRST_CHAMPION_VALUE, NO_BAN]
        );
        let keys: Vec<Option<String>> = (0..20)
            .map(|i| Some(CHAMPIONS[i].key.to_string()))
            .collect();
        let game = GameRecord {
            sides: protocol::Sides {
                blue: Seat::Host,
                red: Seat::Guest,
            },
            actions: keys,
            roles: Some(protocol::RolesBySeat {
                host: vec![
                    protocol::Role::Mid,
                    protocol::Role::Top,
                    protocol::Role::Jungle,
                    protocol::Role::Bot,
                    protocol::Role::Support,
                ],
                guest: protocol::Role::ALL.to_vec(),
            }),
        };
        // Blue pick 1 is step 6: the host's first pick, mid.
        let tags = role_tags(&game);
        assert!(tags.contains(&(6, crate::roles::Role::Mid.bit())));
        assert!(
            tags.contains(&(7, crate::roles::Role::Top.bit())),
            "red pick 1: guest top"
        );
        assert_eq!(tags.len(), 10);
        // Fearless rows put the now-blue player's picks first: swapped sides here.
        let mut state: State = match protocol::ServerMsg::parse(
            r#"{"t":"state","phase":"draft","game":2,"games":3,"fearless":"soft","timers":false,"roles":false,
            "sides":{"blue":"guest","red":"host"},"players":{"host":{"name":"","online":true,"ready":false},"guest":null},
            "actions":[],"remaining_ms":null,"takeback":null,"role_status":{"host":false,"guest":false},
            "history":[],"spectators":0,"closed":null}"#,
        )
        .unwrap()
        {
            protocol::ServerMsg::State(s) => *s,
            _ => unreachable!(),
        };
        state.history.push(game);
        let f = fearless_for(&state).unwrap();
        assert_eq!(f.game, 2);
        assert_eq!(f.mode, Mode::Soft);
        // The guest (blue now) picked steps 7, 8, ... in game 1.
        assert_eq!(f.rows[0][0], value_of_key(CHAMPIONS[7].key).unwrap());
        assert_eq!(f.rows[0][HALF], value_of_key(CHAMPIONS[6].key).unwrap());
        assert!(f.rows[1].iter().all(|&v| v == 0));
    }
}
