// The versus draft rules (see protocol/PROTOCOL.md): a room's state and every change to
// it, as plain functions on plain data. No I/O and no clock: callers pass `now`, so the
// rules can be tested on their own and the Durable Object only stores and forwards.

import championsFile from "../../protocol/champions.json" with { type: "json" };
import orderFile from "../../protocol/draft_order.json" with { type: "json" };

export type Side = "blue" | "red";
export type Seat = "host" | "guest";
export type Action = "ban" | "pick";
export type Role = "top" | "jungle" | "mid" | "bot" | "support";
export type FearlessMode = "off" | "hard" | "soft";
export type Phase = "lobby" | "draft" | "roles" | "done" | "over";

export const ROLES: readonly Role[] = ["top", "jungle", "mid", "bot", "support"];
export const SEATS: readonly Seat[] = ["host", "guest"];

export interface Step {
  team: Side;
  action: Action;
  number: number;
}

export const STEPS: readonly Step[] = (orderFile.steps as [Side, Action, number][]).map(
  ([team, action, number]) => ({ team, action, number }),
);
export const CHAMPION_LIST: readonly string[] = championsFile.champions;
const CHAMPIONS: ReadonlySet<string> = new Set(CHAMPION_LIST);

export interface Settings {
  side: Side;
  timers: boolean;
  ban_seconds: number;
  pick_seconds: number;
  roles: boolean;
  roles_seconds: number;
  games: number;
  fearless: FearlessMode;
}

export interface Game {
  sides: Record<Side, Seat>;
  actions: (string | null)[];
  roles: Record<Seat, Role[]> | null;
}

export interface Room {
  settings: Settings;
  phase: Phase;
  /** The game being played or last played, from 1. */
  game: number;
  sides: Record<Side, Seat>;
  names: Record<Seat, string>;
  guestJoined: boolean;
  ready: Record<Seat, boolean>;
  actions: (string | null)[];
  /** When the current step or role phase ends (ms since the epoch); null when untimed. */
  deadline: number | null;
  /** Time left while a takeback request pauses the timer. */
  paused: number | null;
  hover: Partial<Record<Seat, string>>;
  takeback: Seat | null;
  /** How many actions the waiting takeback keeps: the draft goes back to that step.
   *  Missing in rooms stored before takebacks could go back further (the last action). */
  takebackTo?: number | null;
  roles: Partial<Record<Seat, Role[]>>;
  history: Game[];
  closed: null | "left" | "expired";
}

/** A refused request: a short code and a message for people. */
export interface Refusal {
  code: string;
  message: string;
}

const refuse = (code: string, message: string): Refusal => ({ code, message });

// ---------------------------------------------------------------------------------------
// Input checks

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Whether `obj` has exactly `required` and at most `optional` besides. */
export function hasOnlyKeys(
  obj: Record<string, unknown>,
  required: readonly string[],
  optional: readonly string[] = [],
): boolean {
  const keys = Object.keys(obj);
  return (
    required.every((k) => Object.hasOwn(obj, k)) &&
    keys.every((k) => required.includes(k) || optional.includes(k))
  );
}

function intIn(v: unknown, lo: number, hi: number): v is number {
  return typeof v === "number" && Number.isInteger(v) && v >= lo && v <= hi;
}

/** Room settings from a request body, or why they're refused. */
export function parseSettings(raw: unknown): Settings | Refusal {
  const bad = (what: string) => refuse("bad_settings", `Bad setting: ${what}.`);
  if (!isObject(raw)) return bad("settings");
  const keys = [
    "side",
    "timers",
    "ban_seconds",
    "pick_seconds",
    "roles",
    "roles_seconds",
    "games",
    "fearless",
  ];
  if (!hasOnlyKeys(raw, keys)) return bad("unknown or missing fields");
  const { side, timers, ban_seconds, pick_seconds, roles, roles_seconds, games, fearless } =
    raw;
  if (side !== "blue" && side !== "red") return bad("side");
  if (typeof timers !== "boolean") return bad("timers");
  if (!intIn(ban_seconds, 10, 120)) return bad("ban_seconds");
  if (!intIn(pick_seconds, 10, 120)) return bad("pick_seconds");
  if (typeof roles !== "boolean") return bad("roles");
  if (!intIn(roles_seconds, 10, 300)) return bad("roles_seconds");
  if (!intIn(games, 1, 5)) return bad("games");
  if (fearless !== "off" && fearless !== "hard" && fearless !== "soft") return bad("fearless");
  return { side, timers, ban_seconds, pick_seconds, roles, roles_seconds, games, fearless };
}

/** A display name: control and formatting characters removed, trimmed, at most 24
 *  characters. `null` when it isn't a string of reasonable length. */
export function cleanName(raw: unknown): string | null {
  if (raw === undefined) return "";
  if (typeof raw !== "string" || raw.length > 200) return null;
  const cleaned = raw.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, "").trim();
  return Array.from(cleaned).slice(0, 24).join("").trim();
}

export function isChampion(key: unknown): key is string {
  return typeof key === "string" && CHAMPIONS.has(key);
}

// ---------------------------------------------------------------------------------------
// The room

export function newRoom(settings: Settings, hostName: string): Room {
  const guestSide: Side = settings.side === "blue" ? "red" : "blue";
  return {
    settings,
    phase: "lobby",
    game: 1,
    sides: { [settings.side]: "host", [guestSide]: "guest" } as Record<Side, Seat>,
    names: { host: hostName, guest: "" },
    guestJoined: false,
    ready: { host: false, guest: false },
    actions: [],
    deadline: null,
    paused: null,
    hover: {},
    takeback: null,
    takebackTo: null,
    roles: {},
    history: [],
    closed: null,
  };
}

export const other = (seat: Seat): Seat => (seat === "host" ? "guest" : "host");

export function sideOf(room: Room, seat: Seat): Side {
  return room.sides.blue === seat ? "blue" : "red";
}

/** The current step and the seat whose turn it is, in the draft. */
export function turn(room: Room): { step: number; seat: Seat } | null {
  if (room.phase !== "draft" || room.actions.length >= STEPS.length) return null;
  const step = room.actions.length;
  return { step, seat: room.sides[STEPS[step].team] };
}

function stepMs(room: Room, step: number): number {
  const s = room.settings;
  return (STEPS[step].action === "ban" ? s.ban_seconds : s.pick_seconds) * 1000;
}

/** The champions `seat` picked in `game`, in pick order. */
export function picksOf(game: Game, seat: Seat): string[] {
  const out: string[] = [];
  game.actions.forEach((champion, i) => {
    const s = STEPS[i];
    if (s.action === "pick" && game.sides[s.team] === seat && champion !== null) {
      out.push(champion);
    }
  });
  return out;
}

/** Whether fearless keeps `seat` from choosing `champion` for `action` this game. */
export function fearlessLocked(room: Room, seat: Seat, champion: string, action: Action): boolean {
  switch (room.settings.fearless) {
    case "off":
      return false;
    case "hard":
      return room.history.some((g) => SEATS.some((s) => picksOf(g, s).includes(champion)));
    case "soft":
      return action === "pick" && room.history.some((g) => picksOf(g, seat).includes(champion));
  }
}

/** Why `champion` (null: no ban) can't be the action at `step` for `seat`, or null. */
export function refusalFor(
  room: Room,
  seat: Seat,
  step: number,
  champion: string | null,
): Refusal | null {
  const action = STEPS[step].action;
  if (champion === null) {
    return action === "ban" ? null : refuse("no_pick", "A pick needs a champion.");
  }
  if (!isChampion(champion)) return refuse("unknown_champion", "Unknown champion.");
  if (room.actions.includes(champion)) {
    return refuse("taken", "That champion is already banned or picked.");
  }
  if (fearlessLocked(room, seat, champion, action)) {
    return refuse("fearless", "Fearless locks that champion.");
  }
  return null;
}

function startStep(room: Room, now: number): void {
  room.deadline = room.settings.timers ? now + stepMs(room, room.actions.length) : null;
  room.paused = null;
  room.hover = {};
}

function startGame(room: Room, now: number): void {
  if (room.phase === "done") room.game += 1;
  room.phase = "draft";
  room.actions = [];
  room.roles = {};
  room.takeback = null;
  room.takebackTo = null;
  room.ready = { host: false, guest: false };
  startStep(room, now);
}

function finishGame(room: Room): void {
  room.history.push({
    sides: { ...room.sides },
    actions: [...room.actions],
    roles: room.settings.roles
      ? { host: room.roles.host ?? [...ROLES], guest: room.roles.guest ?? [...ROLES] }
      : null,
  });
  room.phase = room.game < room.settings.games ? "done" : "over";
  room.deadline = null;
  room.paused = null;
  room.hover = {};
  room.takeback = null;
  room.takebackTo = null;
  room.ready = { host: false, guest: false };
}

/** Records `champion` as the current step's action and moves on. */
function record(room: Room, champion: string | null, now: number): void {
  room.actions.push(champion);
  if (room.actions.length < STEPS.length) {
    startStep(room, now);
  } else if (room.settings.roles) {
    room.phase = "roles";
    room.roles = {};
    room.hover = {};
    room.deadline = room.settings.timers ? now + room.settings.roles_seconds * 1000 : null;
  } else {
    finishGame(room);
  }
}

// ---------------------------------------------------------------------------------------
// Requests. Each changes `room` and returns null, or returns why it was refused (and
// changes nothing).

const closedRefusal = refuse("closed", "The room has ended.");

export function join(room: Room, name: string): Refusal | null {
  if (room.closed) return closedRefusal;
  if (room.guestJoined) return refuse("seat_taken", "Someone already joined this room.");
  room.guestJoined = true;
  room.names.guest = name;
  return null;
}

export function setReady(room: Room, seat: Seat, ready: boolean, now: number): Refusal | null {
  if (room.closed) return closedRefusal;
  if (room.phase !== "lobby" && room.phase !== "done") {
    return refuse("wrong_phase", "Not between games.");
  }
  if (!room.guestJoined) return refuse("no_opponent", "Nobody has joined yet.");
  room.ready[seat] = ready;
  if (room.ready.host && room.ready.guest) startGame(room, now);
  return null;
}

export function swapSides(room: Room, seat: Seat): Refusal | null {
  if (room.closed) return closedRefusal;
  if (seat !== "host") return refuse("not_host", "Only the room's host can swap sides.");
  if (room.phase !== "lobby" && room.phase !== "done") {
    return refuse("wrong_phase", "Sides can only be swapped between games.");
  }
  room.sides = { blue: room.sides.red, red: room.sides.blue };
  room.ready = { host: false, guest: false };
  return null;
}

export function setHover(room: Room, seat: Seat, champion: unknown): Refusal | null {
  const t = turn(room);
  if (!t || t.seat !== seat) return refuse("not_your_turn", "It isn't your turn.");
  if (!isChampion(champion)) return refuse("unknown_champion", "Unknown champion.");
  room.hover[seat] = champion;
  return null;
}

export function act(
  room: Room,
  seat: Seat,
  step: number,
  champion: string | null,
  now: number,
): Refusal | null {
  if (room.closed) return closedRefusal;
  const t = turn(room);
  if (!t || t.seat !== seat) return refuse("not_your_turn", "It isn't your turn.");
  if (step !== t.step) return refuse("wrong_step", "That step is already over.");
  if (room.takeback) return refuse("takeback_pending", "A takeback request is waiting.");
  const why = refusalFor(room, seat, step, champion);
  if (why) return why;
  record(room, champion, now);
  return null;
}

/** Asks to take the draft back to step `to` (that many actions stay; the default, the
 *  last action only). */
export function requestTakeback(
  room: Room,
  seat: Seat,
  now: number,
  to: number = room.actions.length - 1,
): Refusal | null {
  if (room.closed) return closedRefusal;
  if (room.phase !== "draft" && room.phase !== "roles") {
    return refuse("wrong_phase", "Nothing to take back now.");
  }
  if (room.actions.length === 0) return refuse("nothing", "Nothing to take back yet.");
  if (room.takeback) return refuse("takeback_pending", "A takeback request is waiting.");
  if (!Number.isInteger(to) || to < 0 || to >= room.actions.length) {
    return refuse("bad_step", "That step hasn't been played yet.");
  }
  room.takeback = seat;
  room.takebackTo = to;
  room.paused = room.deadline === null ? null : Math.max(0, room.deadline - now);
  room.deadline = null;
  return null;
}

export function answerTakeback(
  room: Room,
  seat: Seat,
  accept: boolean,
  now: number,
): Refusal | null {
  if (room.closed) return closedRefusal;
  if (!room.takeback) return refuse("no_takeback", "There is no takeback request.");
  if (room.takeback === seat) return refuse("own_request", "The other player answers it.");
  const to = takebackTarget(room);
  room.takeback = null;
  room.takebackTo = null;
  if (accept) {
    room.actions.length = to;
    room.phase = "draft";
    room.roles = {};
    startStep(room, now);
  } else {
    room.deadline = room.paused === null ? null : now + room.paused;
    room.paused = null;
  }
  return null;
}

/** The step a waiting takeback goes back to. */
function takebackTarget(room: Room): number {
  return room.takebackTo ?? room.actions.length - 1;
}

export function submitRoles(room: Room, seat: Seat, roles: unknown): Refusal | null {
  if (room.closed) return closedRefusal;
  if (room.phase !== "roles") return refuse("wrong_phase", "Not the role phase.");
  if (room.takeback) return refuse("takeback_pending", "A takeback request is waiting.");
  if (
    !Array.isArray(roles) ||
    roles.length !== ROLES.length ||
    !ROLES.every((r) => roles.includes(r))
  ) {
    return refuse("bad_roles", "Give each of the five roles once.");
  }
  room.roles[seat] = roles as Role[];
  if (room.roles.host && room.roles.guest) finishGame(room);
  return null;
}

export function leave(room: Room): void {
  room.closed = "left";
  room.deadline = null;
}

/** Applies a timeout if the current step or role phase is over. `random` gives a number
 *  in [0, 1). Returns whether anything changed. */
export function tick(room: Room, now: number, random: () => number): boolean {
  if (room.closed || room.deadline === null || now < room.deadline || room.takeback) {
    return false;
  }
  if (room.phase === "roles") {
    for (const seat of SEATS) room.roles[seat] ??= [...ROLES];
    finishGame(room);
    return true;
  }
  const t = turn(room);
  if (!t) return false;
  const hovered = room.hover[t.seat];
  let champion: string | null;
  if (hovered !== undefined && refusalFor(room, t.seat, t.step, hovered) === null) {
    champion = hovered;
  } else if (STEPS[t.step].action === "ban") {
    champion = null;
  } else {
    const open = CHAMPION_LIST.filter((c) => refusalFor(room, t.seat, t.step, c) === null);
    champion = open.length > 0 ? open[Math.floor(random() * open.length)] : null;
  }
  record(room, champion, now);
  return true;
}

/** The `state` message (see the protocol). */
export function view(
  room: Room,
  now: number,
  online: Record<Seat, boolean>,
  spectators: number,
) {
  const player = (seat: Seat) => ({
    name: room.names[seat],
    online: online[seat],
    ready: room.ready[seat],
  });
  return {
    t: "state",
    phase: room.phase,
    game: room.game,
    games: room.settings.games,
    fearless: room.settings.fearless,
    timers: room.settings.timers,
    roles: room.settings.roles,
    sides: room.sides,
    players: { host: player("host"), guest: room.guestJoined ? player("guest") : null },
    actions: room.actions,
    remaining_ms: room.deadline === null ? null : Math.max(0, room.deadline - now),
    takeback: room.takeback,
    takeback_to: room.takeback ? takebackTarget(room) : null,
    role_status: { host: room.roles.host !== undefined, guest: room.roles.guest !== undefined },
    history: room.history,
    spectators,
    closed: room.closed,
  };
}
