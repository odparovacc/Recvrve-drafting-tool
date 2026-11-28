//! The messages of the versus protocol (`protocol/PROTOCOL.md`), and the checks every
//! message from the server passes before the app uses it.
//!
//! The server is trusted to run the draft, not to send well-formed data: anything out of
//! range, unknown or inconsistent is refused here as a whole (the connection is dropped),
//! so the rest of the app only ever sees valid states.

use serde::{Deserialize, Serialize};

use crate::draft::{Action, DRAFT_ORDER};

/// The protocol version this app speaks.
pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seat {
    Host,
    Guest,
}

impl Seat {
    pub fn other(self) -> Seat {
        match self {
            Seat::Host => Seat::Guest,
            Seat::Guest => Seat::Host,
        }
    }
}

/// Who this connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum You {
    Host,
    Guest,
    Spectator,
}

impl You {
    pub fn seat(self) -> Option<Seat> {
        match self {
            You::Host => Some(Seat::Host),
            You::Guest => Some(Seat::Guest),
            You::Spectator => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Blue,
    Red,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FearlessMode {
    Off,
    Hard,
    Soft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Lobby,
    Draft,
    Roles,
    Done,
    Over,
}

/// A role, as the protocol names them (the same keys as `roles::Role::key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Top,
    Jungle,
    Mid,
    Bot,
    Support,
}

impl Role {
    pub const ALL: [Role; 5] = [Role::Top, Role::Jungle, Role::Mid, Role::Bot, Role::Support];

    pub fn app(self) -> crate::roles::Role {
        match self {
            Role::Top => crate::roles::Role::Top,
            Role::Jungle => crate::roles::Role::Jungle,
            Role::Mid => crate::roles::Role::Mid,
            Role::Bot => crate::roles::Role::Bot,
            Role::Support => crate::roles::Role::Support,
        }
    }
}

/// Room settings, as sent when creating a room.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Settings {
    pub side: Side,
    pub timers: bool,
    pub ban_seconds: u32,
    pub pick_seconds: u32,
    pub roles: bool,
    pub roles_seconds: u32,
    pub games: u32,
    pub fearless: FearlessMode,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            side: Side::Blue,
            timers: true,
            ban_seconds: 30,
            pick_seconds: 30,
            roles: false,
            roles_seconds: 60,
            games: 1,
            fearless: FearlessMode::Off,
        }
    }
}

#[derive(Serialize)]
pub struct CreateRequest<'a> {
    pub v: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub name: &'a str,
    pub settings: &'a Settings,
}

/// The answer to a room creation.
#[derive(Clone, Debug, Deserialize)]
pub struct Created {
    pub v: u32,
    pub room: String,
    pub token: String,
    pub join: String,
    pub watch: String,
}

/// How a connection identifies itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Seat(String),
    Join(String),
    Watch(String),
}

/// A message to the server.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    Hello {
        v: u32,
        auth: Auth,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Ready {
        ready: bool,
    },
    Swap,
    /// The champion locked in if time runs out. The app locks a champion in on click,
    /// so it never sends this; the server supports it for other clients.
    #[allow(dead_code)]
    Hover {
        champion: String,
    },
    Act {
        step: u8,
        champion: Option<String>,
    },
    /// Asks to take the draft back to step `to`: that many actions stay (the last action
    /// alone is `actions.len() - 1`).
    Takeback {
        to: u8,
    },
    Answer {
        accept: bool,
    },
    Roles {
        roles: Vec<Role>,
    },
    Leave,
}

/// A message from the server.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    Welcome {
        v: u32,
        you: You,
        #[serde(default)]
        token: Option<String>,
    },
    State(Box<State>),
    Error {
        code: String,
        message: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Sides {
    pub blue: Seat,
    pub red: Seat,
}

impl Sides {
    pub fn seat(&self, side: crate::draft::Team) -> Seat {
        match side {
            crate::draft::Team::Blue => self.blue,
            crate::draft::Team::Red => self.red,
        }
    }

    pub fn side_of(&self, seat: Seat) -> crate::draft::Team {
        if self.blue == seat {
            crate::draft::Team::Blue
        } else {
            crate::draft::Team::Red
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Player {
    pub name: String,
    pub online: bool,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Players {
    pub host: Player,
    pub guest: Option<Player>,
}

impl Players {
    pub fn get(&self, seat: Seat) -> Option<&Player> {
        match seat {
            Seat::Host => Some(&self.host),
            Seat::Guest => self.guest.as_ref(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct PerSeat<T> {
    pub host: T,
    pub guest: T,
}

impl<T: Copy> PerSeat<T> {
    pub fn get(&self, seat: Seat) -> T {
        match seat {
            Seat::Host => self.host,
            Seat::Guest => self.guest,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct GameRecord {
    pub sides: Sides,
    pub actions: Vec<Option<String>>,
    pub roles: Option<RolesBySeat>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct RolesBySeat {
    pub host: Vec<Role>,
    pub guest: Vec<Role>,
}

impl RolesBySeat {
    pub fn get(&self, seat: Seat) -> &[Role] {
        match seat {
            Seat::Host => &self.host,
            Seat::Guest => &self.guest,
        }
    }
}

/// The room as the server shows it (the `state` message).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct State {
    pub phase: Phase,
    pub game: u8,
    pub games: u8,
    pub fearless: FearlessMode,
    pub timers: bool,
    pub roles: bool,
    pub sides: Sides,
    pub players: Players,
    pub actions: Vec<Option<String>>,
    pub remaining_ms: Option<u64>,
    pub takeback: Option<Seat>,
    /// The step the waiting takeback goes back to (servers before this was added: the
    /// last action).
    #[serde(default)]
    pub takeback_to: Option<u8>,
    pub role_status: PerSeat<bool>,
    pub history: Vec<GameRecord>,
    pub spectators: u32,
    pub closed: Option<String>,
}

/// Longest display name, in characters (the server's limit too).
pub const MAX_NAME: usize = 24;

/// A display name made safe to show: control and formatting characters removed,
/// trimmed, at most [`MAX_NAME`] characters.
pub fn clean_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect();
    kept.trim()
        .chars()
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Unicode format characters that change how text around them shows (bidi overrides,
/// zero-width joiners and the like).
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
        | '\u{2028}' | '\u{2029}')
}

/// Short server text (error codes and messages) made safe to show.
fn clean_text(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .take(max)
        .collect()
}

/// Checks a game's actions: at most 20, known champions, no ban-only "no ban" at a pick,
/// no champion twice.
fn check_actions(actions: &[Option<String>]) -> Result<(), String> {
    if actions.len() > DRAFT_ORDER.len() {
        return Err("too many actions".into());
    }
    let mut seen = std::collections::HashSet::new();
    for (i, a) in actions.iter().enumerate() {
        match a {
            None if DRAFT_ORDER[i].action == Action::Pick => {
                // The server picks at random on a timeout, so this only happens if no
                // champion was left; allowed, shown as an empty pick.
            }
            None => {}
            Some(key) => {
                if super::value_of_key(key).is_none() {
                    return Err(format!("unknown champion {}", clean_text(key, 40)));
                }
                if !seen.insert(key.as_str()) {
                    return Err("a champion twice in one game".into());
                }
            }
        }
    }
    Ok(())
}

fn check_roles(roles: &[Role]) -> Result<(), String> {
    if roles.len() != Role::ALL.len() || !Role::ALL.iter().all(|r| roles.contains(r)) {
        return Err("bad roles".into());
    }
    Ok(())
}

impl ServerMsg {
    /// Parses and checks one message; `Err` says why it is refused.
    pub fn parse(text: &str) -> Result<ServerMsg, String> {
        let mut msg: ServerMsg =
            serde_json::from_str(text).map_err(|e| format!("malformed message ({e})"))?;
        match &mut msg {
            ServerMsg::Welcome { v, token, .. } => {
                if *v != VERSION {
                    return Err("unsupported protocol version".into());
                }
                if let Some(t) = token
                    && (t.len() != 32 || !t.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err("malformed token".into());
                }
            }
            ServerMsg::State(state) => state.check()?,
            ServerMsg::Error { code, message } => {
                *code = clean_text(code, 40);
                *message = clean_text(message, 200);
            }
        }
        Ok(msg)
    }
}

impl State {
    /// The step a waiting takeback goes back to (that many actions stay).
    pub fn takeback_target(&self) -> Option<usize> {
        self.takeback?;
        match self.takeback_to {
            Some(to) => Some(usize::from(to)),
            None => self.actions.len().checked_sub(1),
        }
    }

    /// Checks the state is consistent and cleans the names (see [`ServerMsg::parse`]).
    fn check(&mut self) -> Result<(), String> {
        if !(1..=5).contains(&self.games) || !(1..=self.games).contains(&self.game) {
            return Err("bad game number".into());
        }
        if self.sides.blue == self.sides.red {
            return Err("bad sides".into());
        }
        check_actions(&self.actions)?;
        if self.phase == Phase::Draft && self.actions.len() >= DRAFT_ORDER.len() {
            return Err("draft past its end".into());
        }
        if self.history.len() > usize::from(self.games) {
            return Err("too many games".into());
        }
        for g in &self.history {
            if g.actions.len() != DRAFT_ORDER.len() || g.sides.blue == g.sides.red {
                return Err("bad finished game".into());
            }
            check_actions(&g.actions)?;
            if let Some(r) = &g.roles {
                check_roles(&r.host)?;
                check_roles(&r.guest)?;
            }
        }
        if self
            .takeback_to
            .is_some_and(|to| usize::from(to) >= self.actions.len())
        {
            return Err("takeback past the draft".into());
        }
        // At most ten minutes: the longest timer is five.
        self.remaining_ms = self.remaining_ms.map(|ms| ms.min(600_000));
        self.players.host.name = clean_name(&self.players.host.name);
        if let Some(g) = &mut self.players.guest {
            g.name = clean_name(&g.name);
        }
        self.closed = self.closed.as_deref().map(|c| match c {
            "left" | "expired" => c.to_string(),
            _ => "ended".to_string(),
        });
        self.spectators = self.spectators.min(1000);
        Ok(())
    }

    /// The step being chosen and the seat choosing it, in the draft.
    pub fn turn(&self) -> Option<(usize, Seat)> {
        if self.phase != Phase::Draft {
            return None;
        }
        let step = self.actions.len();
        DRAFT_ORDER
            .get(step)
            .map(|s| (step, self.sides.seat(s.team)))
    }

    /// The champions `seat` picked in `game`, in pick order (by key).
    pub fn picks_of(game: &GameRecord, seat: Seat) -> Vec<&str> {
        game.actions
            .iter()
            .zip(DRAFT_ORDER.iter())
            .filter(|(_, s)| s.action == Action::Pick && game.sides.seat(s.team) == seat)
            .filter_map(|(a, _)| a.as_deref())
            .collect()
    }

    /// Whether fearless keeps `seat` from choosing `key` for `action` in this game (the
    /// same rule as the server's).
    pub fn fearless_locked(&self, seat: Seat, key: &str, action: Action) -> bool {
        match self.fearless {
            FearlessMode::Off => false,
            FearlessMode::Hard => self.history.iter().any(|g| {
                State::picks_of(g, Seat::Host).contains(&key)
                    || State::picks_of(g, Seat::Guest).contains(&key)
            }),
            FearlessMode::Soft => {
                action == Action::Pick
                    && self
                        .history
                        .iter()
                        .any(|g| State::picks_of(g, seat).contains(&key))
            }
        }
    }

    /// Whether `seat` may choose `key` (None: no ban) now: its turn, not taken this game,
    /// not locked by fearless, no takeback waiting.
    pub fn allows(&self, seat: Seat, key: Option<&str>) -> bool {
        let Some((step, turn)) = self.turn() else {
            return false;
        };
        if turn != seat || self.takeback.is_some() {
            return false;
        }
        let action = DRAFT_ORDER[step].action;
        match key {
            None => action == Action::Ban,
            Some(k) => {
                !self.actions.iter().any(|a| a.as_deref() == Some(k))
                    && !self.fearless_locked(seat, k, action)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_json(actions: &str, history: &str) -> String {
        format!(
            r#"{{"t":"state","phase":"draft","game":1,"games":3,"fearless":"hard","timers":true,"roles":false,
            "sides":{{"blue":"host","red":"guest"}},
            "players":{{"host":{{"name":"Al\u202eice","online":true,"ready":false}},"guest":null}},
            "actions":{actions},"remaining_ms":12000,"takeback":null,
            "role_status":{{"host":false,"guest":false}},"history":{history},"spectators":0,"closed":null}}"#
        )
    }

    #[test]
    fn client_messages_match_the_protocol() {
        let hello = ClientMsg::Hello {
            v: 1,
            auth: Auth::Join("abc".into()),
            name: None,
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"t":"hello","v":1,"auth":{"join":"abc"}}"#
        );
        assert_eq!(
            serde_json::to_string(&ClientMsg::Takeback { to: 3 }).unwrap(),
            r#"{"t":"takeback","to":3}"#
        );
        assert_eq!(
            serde_json::to_string(&ClientMsg::Swap).unwrap(),
            r#"{"t":"swap"}"#
        );
        assert_eq!(
            serde_json::to_string(&ClientMsg::Act {
                step: 3,
                champion: None
            })
            .unwrap(),
            r#"{"t":"act","step":3,"champion":null}"#
        );
        assert_eq!(
            serde_json::to_string(&ClientMsg::Roles {
                roles: vec![Role::Top, Role::Support]
            })
            .unwrap(),
            r#"{"t":"roles","roles":["top","support"]}"#
        );
    }

    #[test]
    fn states_are_checked_and_cleaned() {
        let ok = ServerMsg::parse(&state_json(r#"["Ahri",null,"Zed"]"#, "[]")).unwrap();
        let ServerMsg::State(s) = ok else {
            panic!("a state")
        };
        assert_eq!(s.players.host.name, "Alice", "bidi override removed");
        assert_eq!(s.turn(), Some((3, Seat::Guest)));
        assert!(s.allows(Seat::Guest, Some("Annie")));
        assert!(!s.allows(Seat::Guest, Some("Ahri")), "taken");
        assert!(!s.allows(Seat::Host, Some("Annie")), "not the host's turn");
        assert!(s.allows(Seat::Guest, None), "no ban at a ban");
        for bad in [
            state_json(r#"["Nobody"]"#, "[]"),
            state_json(r#"["Ahri","Ahri"]"#, "[]"),
            state_json(&format!("[{}]", vec!["null"; 21].join(",")), "[]"),
            state_json(
                "[]",
                r#"[{"sides":{"blue":"host","red":"host"},"actions":[],"roles":null}]"#,
            ),
            state_json("[]", "[]").replace(r#""game":1"#, r#""game":4"#),
            state_json("[]", "[]").replace(r#""t":"state""#, r#""t":"other""#),
            "{}".to_string(),
            "not json".to_string(),
        ] {
            assert!(ServerMsg::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn fearless_follows_the_server_rules() {
        let pick_game: Vec<String> = (0..20)
            .map(|i| format!("\"{}\"", crate::champions::CHAMPIONS[i].key))
            .collect();
        let history = format!(
            r#"[{{"sides":{{"blue":"host","red":"guest"}},"actions":[{}],"roles":null}}]"#,
            pick_game.join(",")
        );
        let ServerMsg::State(mut s) = ServerMsg::parse(&state_json("[]", &history)).unwrap() else {
            panic!()
        };
        // Step 6 (blue pick 1) was the host's in game 1.
        let host_pick = crate::champions::CHAMPIONS[6].key;
        let ban = crate::champions::CHAMPIONS[0].key;
        assert!(
            s.fearless_locked(Seat::Guest, host_pick, Action::Ban),
            "hard: everyone"
        );
        assert!(
            !s.fearless_locked(Seat::Guest, ban, Action::Pick),
            "bans aren't locked"
        );
        s.fearless = FearlessMode::Soft;
        assert!(s.fearless_locked(Seat::Host, host_pick, Action::Pick));
        assert!(!s.fearless_locked(Seat::Guest, host_pick, Action::Pick));
        assert!(!s.fearless_locked(Seat::Host, host_pick, Action::Ban));
    }

    #[test]
    fn names_and_errors_are_cleaned() {
        assert_eq!(clean_name("  a\u{0000}b\u{202E}c\n "), "abc");
        assert_eq!(clean_name(&"x".repeat(40)).chars().count(), MAX_NAME);
        let ServerMsg::Error { message, .. } =
            ServerMsg::parse(r#"{"t":"error","code":"x","message":"hi\u202e there"}"#).unwrap()
        else {
            panic!()
        };
        assert_eq!(message, "hi there");
        assert!(ServerMsg::parse(r#"{"t":"welcome","v":2,"you":"host"}"#).is_err());
        assert!(ServerMsg::parse(r#"{"t":"welcome","v":1,"you":"host","token":"zz"}"#).is_err());
        assert!(ServerMsg::parse(r#"{"t":"welcome","v":1,"you":"admin"}"#).is_err());
    }
}
