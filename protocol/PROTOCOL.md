# Recvrve versus protocol, version 1

Two players draft against each other through a server; spectators can watch. The server
(`server/`, a Cloudflare Worker with one Durable Object per room) owns the draft: it alone
decides whose turn it is, what is legal and when time runs out. Clients send requests and
show the state the server sends back; each client also adds the drafted line to its own
tree. Nothing is sent from one client to the other directly.

Default server: `https://odparova.cc`.

## Shared data

- `champions.json`: champion keys in value order (a champion's app value is 16 + its
  index). The protocol names champions by key, e.g. `"Aatrox"`, `"MonkeyKing"`. A key
  the server doesn't list is refused, so the server must be redeployed when champions are
  added. New champions are appended, never inserted.
- `draft_order.json`: the 20 steps, `[team, action, number]`, the same as `DRAFT_ORDER` in
  `src/draft.rs`.

`cargo test versus` fails if either file differs from the app.

## Rooms and links

A room has a random id (10 characters) and two random keys (16 characters each, from
`abcdefghijkmnpqrstuvwxyz23456789`, about 80 bits): the **join key** for the second player
and the **watch key** for spectators. Links:

- join: `https://odparova.cc/join/<room>-<joinkey>`
- watch: `https://odparova.cc/watch/<room>-<watchkey>`

Opening a link in a browser shows a page with an "Open in Recvrve" button
(`recvrve://join/<room>-<joinkey>`, `recvrve://watch/...`) and the link to paste into
the app. The app accepts either form, and the bare `<room>-<key>`.

Each player gets a **seat token** (32 hex characters): the host when creating the room,
the guest when first joining with the join key. A seat token lets its player reconnect;
the join key works only while the guest seat is free. Tokens and keys are never sent to
the other player or to spectators, and the server only stores their SHA-256.

## HTTP

`POST /v1/rooms` with a JSON body (at most 2 KiB):

```json
{ "v": 1, "name": "Alice", "settings": {
    "side": "blue", "timers": true, "ban_seconds": 30, "pick_seconds": 30,
    "roles": true, "roles_seconds": 60, "games": 3, "fearless": "hard" } }
```

- `side`: the host's side in the first game, `"blue"` or `"red"`.
- `timers`: whether turns are timed. `ban_seconds` and `pick_seconds` (10-120) per step,
  `roles_seconds` (10-300) for the role phase.
- `roles`: after the last pick, each player must give each of their champions a role.
- `games`: games in the series, 1-5. `fearless`: `"off"`, `"hard"` (a champion picked in
  an earlier game of the series can't be banned or picked by anyone) or `"soft"` (it can't
  be picked again by the player who picked it).
- `name`: the host's display name (optional, see Names).

Answer `201`:

```json
{ "v": 1, "room": "k3m9...", "token": "<host seat token>",
  "join": "https://odparova.cc/join/k3m9...-...", "watch": "https://odparova.cc/watch/..." }
```

Errors: `400` (bad body), `413` (too large), `429` (too many rooms from this address).

`GET /v1/rooms/<room>/ws` upgrades to a WebSocket (below). `GET /join/...` and
`GET /watch/...` serve the landing page. Anything else is `404`.

## WebSocket

Every message is one JSON object, UTF-8 text, with a `t` field naming its type. Client
messages are at most 2 KiB; unknown fields, unknown types and wrong types are errors.
`"ping"` (the bare text) is answered with `"pong"` and may be sent any time.

The first message must be `hello`; anything else closes the socket.

### Client to server

| `t` | Fields | Who | |
|---|---|---|---|
| `hello` | `v` (1), `auth`, `name` (optional) | anyone | `auth` is `{"seat": token}`, `{"join": key}` or `{"watch": key}` |
| `ready` | `ready` (bool) | players | in the lobby and between games; the game starts when both are ready |
| `swap` | | host | swap sides, in the lobby or between games |
| `hover` | `champion` | the player whose turn it is | the champion locked in if their time runs out; never shown to anyone |
| `act` | `step`, `champion` | the player whose turn it is | `step` must be the current step (0-19); `champion` is a key, or `null` for no ban (bans only) |
| `takeback` | `to` (optional) | players | ask to take the draft back to step `to`: the actions from `to` on are undone (`to` is how many stay). Without `to`, the last action |
| `answer` | `accept` (bool) | the other player | answer a takeback request |
| `roles` | `roles` | players | the role phase: five roles for the player's picks in pick order, each of `top`, `jungle`, `mid`, `bot`, `support` once |
| `leave` | | players | give up the seat; the room ends for both |

### Server to client

| `t` | Fields | |
|---|---|---|
| `welcome` | `v`, `room`, `you` (`"host"`, `"guest"` or `"spectator"`), `token` (only to a guest joining with the join key) | after a good `hello` |
| `state` | see below | after `welcome`, and to everyone after every change |
| `error` | `code`, `message` | a refused request; the connection stays open |

`state`:

```json
{ "t": "state", "phase": "draft", "game": 1, "games": 3, "fearless": "hard",
  "timers": true, "roles": true,
  "sides": { "blue": "host", "red": "guest" },
  "players": { "host": { "name": "Alice", "online": true, "ready": false },
               "guest": { "name": "Bob", "online": true, "ready": false } },
  "actions": ["Aatrox", null, "Ahri"],
  "remaining_ms": 21500,
  "takeback": null, "takeback_to": null,
  "role_status": { "host": false, "guest": false },
  "history": [ { "sides": { "blue": "host", "red": "guest" },
                 "actions": ["..."], "roles": { "host": ["top", "..."], "guest": ["..."] } } ],
  "spectators": 0, "closed": null }
```

- `phase`: `lobby` (waiting for the guest or for both to be ready), `draft`, `roles`
  (the role phase), `done` (the game is over; with games left, both ready starts the
  next), `over` (the series is over).
- `actions`: the current game's actions so far in draft order (`null` = no ban).
- `remaining_ms`: time left for the current step or the role phase, or `null` when
  untimed or paused. Clients count down from it; the server's clock decides.
- `takeback`: `"host"` or `"guest"` while that player's request waits for an answer (the
  timer is paused meanwhile), else `null`.
- `takeback_to`: the step the waiting request goes back to (how many actions stay), else
  `null`.
- `role_status`: whether each player has sent their roles. The roles themselves are only
  shown in `history`, once both have sent them.
- `history`: the finished games of the series, with sides and roles (`roles` is `null`
  without a role phase).
- `closed`: `null`, or why the room ended (`"left"`, `"expired"`); the server closes the
  sockets after sending it.

### Rules the server applies

- Turns follow `draft_order.json`; `sides` says who is blue. An action is refused when it
  is not the sender's turn, `step` isn't the current step, a takeback is pending, the
  champion was already banned or picked in this game, or fearless locks it (see
  `fearless`; locks come from the picks in `history`).
- Timers (when on): each step has `ban_seconds` or `pick_seconds`. When time runs out
  the hovered champion is locked in if it is still allowed; otherwise a ban becomes no
  ban and a pick a random allowed champion. The role phase has `roles_seconds`; a player
  who hasn't sent roles by then gets them in order (top, jungle, mid, bot, support).
- Takeback: either player may ask during the draft or the role phase, to go back to any
  step already played (`bad_step` otherwise); the other answers. Accepting removes the
  actions from that step on (back to the draft if in the role phase, which clears roles
  sent) and starts that step's time afresh. Declining resumes the timer. One request at a
  time.
- After the last pick: the role phase if `roles`, else the game is done. A game is
  recorded in `history` when done. Sides stay as they are for the next game unless the
  host swaps them.
- Limits: 2 players and 20 spectators per room; a player's newer connection replaces
  the older one; about 20 messages per 10 seconds per connection (more are refused, and a
  flood closes the connection); a room ends 6 hours after its last activity.

## Names

Display names are optional: at most 24 characters after removing control characters and
trimming; empty means no name. Clients show them as plain text.

## Close codes

`1000` room ended, `1008` protocol violation (bad hello, flood, oversized or malformed
messages), `4001` unknown room or bad key/token, `4002` seat taken, `4003` replaced by a
newer connection, `4004` protocol version not supported.
