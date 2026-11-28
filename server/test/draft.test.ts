// Tests for the draft rules: `node --test server/test` (Node 22.18+ runs TypeScript as is).

import { test } from "node:test";
import assert from "node:assert/strict";

import {
  act,
  answerTakeback,
  CHAMPION_LIST,
  cleanName,
  join,
  leave,
  newRoom,
  parseSettings,
  refusalFor,
  requestTakeback,
  type Room,
  type Settings,
  setHover,
  setReady,
  STEPS,
  submitRoles,
  swapSides,
  tick,
  turn,
  view,
} from "../src/draft.ts";

const SETTINGS: Settings = {
  side: "blue",
  timers: true,
  ban_seconds: 30,
  pick_seconds: 30,
  roles: false,
  roles_seconds: 60,
  games: 1,
  fearless: "off",
};

/** A room with both players in and the draft started at time 0. */
function started(overrides: Partial<Settings> = {}): Room {
  const room = newRoom({ ...SETTINGS, ...overrides }, "Alice");
  assert.equal(join(room, "Bob"), null);
  assert.equal(setReady(room, "host", true, 0), null);
  assert.equal(setReady(room, "guest", true, 0), null);
  assert.equal(room.phase, "draft");
  return room;
}

/** Plays the rest of the current game with the first allowed champions from `from`. */
function playOut(room: Room, from = 0, now = 0): void {
  while (turn(room)) {
    const t = turn(room)!;
    let i = from;
    while (refusalFor(room, t.seat, t.step, CHAMPION_LIST[i]) !== null) i++;
    assert.equal(act(room, t.seat, t.step, CHAMPION_LIST[i], now), null);
  }
}

test("settings are checked strictly", () => {
  assert.deepEqual(parseSettings(SETTINGS), SETTINGS);
  for (const bad of [
    null,
    [],
    { ...SETTINGS, extra: 1 },
    { ...SETTINGS, side: "green" },
    { ...SETTINGS, ban_seconds: 5 },
    { ...SETTINGS, pick_seconds: 30.5 },
    { ...SETTINGS, games: 6 },
    { ...SETTINGS, fearless: "on" },
    { ...SETTINGS, timers: "yes" },
  ]) {
    assert.ok("code" in (parseSettings(bad) as object), JSON.stringify(bad));
  }
  const { games: _, ...missing } = SETTINGS;
  assert.ok("code" in (parseSettings(missing) as object));
});

test("names are cleaned", () => {
  assert.equal(cleanName(undefined), "");
  assert.equal(cleanName("  Alice  "), "Alice");
  assert.equal(cleanName("a\u0000b\u202Ec\n"), "abc");
  assert.equal(cleanName("x".repeat(30)), "x".repeat(24));
  assert.equal(cleanName(5), null);
  assert.equal(cleanName("y".repeat(201)), null);
});

test("draft order and data match the app", () => {
  assert.equal(STEPS.length, 20);
  assert.deepEqual(STEPS[0], { team: "blue", action: "ban", number: 1 });
  assert.deepEqual(STEPS[19], { team: "red", action: "pick", number: 5 });
  assert.equal(CHAMPION_LIST[0], "Alistar");
});

test("a game runs in draft order and refuses what breaks it", () => {
  const room = newRoom(SETTINGS, "Alice");
  assert.equal(setReady(room, "host", true, 0)?.code, "no_opponent");
  join(room, "Bob");
  assert.equal(join(room, "Eve")?.code, "seat_taken");
  setReady(room, "host", true, 0);
  assert.equal(room.phase, "lobby");
  setReady(room, "guest", true, 0);
  assert.equal(room.phase, "draft");
  // Blue (the host) bans first.
  assert.deepEqual(turn(room), { step: 0, seat: "host" });
  assert.equal(act(room, "guest", 0, "Ahri", 0)?.code, "not_your_turn");
  assert.equal(act(room, "host", 1, "Ahri", 0)?.code, "wrong_step");
  assert.equal(act(room, "host", 0, "Nobody", 0)?.code, "unknown_champion");
  assert.equal(act(room, "host", 0, null, 0), null, "no ban is fine at a ban");
  assert.equal(act(room, "guest", 1, "Ahri", 0), null);
  assert.equal(act(room, "host", 2, "Ahri", 0)?.code, "taken");
  // Through to the first pick: a pick needs a champion.
  act(room, "host", 2, "Annie", 0);
  act(room, "guest", 3, "Ashe", 0);
  act(room, "host", 4, "Jax", 0);
  act(room, "guest", 5, "Kayle", 0);
  assert.equal(act(room, "host", 6, null, 0)?.code, "no_pick");
  playOut(room, 30);
  assert.equal(room.phase, "over");
  assert.equal(room.history.length, 1);
  assert.equal(room.history[0].actions.length, 20);
  assert.equal(room.history[0].roles, null);
  assert.equal(setReady(room, "host", true, 0)?.code, "wrong_phase");
});

test("timeouts: a ban becomes no ban, a hover is locked in, else a random pick", () => {
  const room = started();
  assert.equal(room.deadline, 30_000);
  assert.equal(tick(room, 29_999, Math.random), false);
  assert.equal(tick(room, 30_000, Math.random), true);
  assert.deepEqual(room.actions, [null]);
  assert.equal(room.deadline, 60_000);
  // Hovers are private and only for the player whose turn it is.
  assert.equal(setHover(room, "host", "Ahri")?.code, "not_your_turn");
  assert.equal(setHover(room, "guest", "Ahri"), null);
  assert.equal(view(room, 30_000, { host: true, guest: true }, 0).actions.length, 1);
  assert.ok(!JSON.stringify(view(room, 30_000, { host: true, guest: true }, 0)).includes("Ahri"));
  tick(room, 60_000, Math.random);
  assert.equal(room.actions[1], "Ahri");
  // To the first pick, then time runs out with nothing hovered.
  for (let i = 2; i < 6; i++) tick(room, 60_000 + (i - 1) * 30_000, Math.random);
  assert.equal(room.actions.length, 6);
  tick(room, 1_000_000, () => 0);
  const picked = room.actions[6];
  assert.ok(picked !== null && CHAMPION_LIST.includes(picked));
  assert.ok(picked !== "Ahri");
  // A hover that is no longer allowed falls back too.
  setHover(room, "guest", "Ahri");
  tick(room, 2_000_000, () => 0);
  assert.notEqual(room.actions[7], "Ahri");
});

test("untimed rooms never time out", () => {
  const room = started({ timers: false });
  assert.equal(room.deadline, null);
  assert.equal(tick(room, 10 ** 12, Math.random), false);
  assert.equal(view(room, 0, { host: true, guest: true }, 0).remaining_ms, null);
});

test("takeback: pauses, the other player answers, accepting undoes the last action", () => {
  const room = started();
  assert.equal(requestTakeback(room, "host", 0)?.code, "nothing");
  act(room, "host", 0, "Ahri", 0);
  act(room, "guest", 1, "Annie", 1_000);
  assert.equal(requestTakeback(room, "host", 11_000), null);
  assert.equal(room.deadline, null);
  assert.equal(room.paused, 20_000);
  assert.equal(requestTakeback(room, "guest", 11_000)?.code, "takeback_pending");
  assert.equal(act(room, "host", 2, "Ashe", 11_000)?.code, "takeback_pending");
  assert.equal(tick(room, 10 ** 9, Math.random), false, "paused");
  assert.equal(answerTakeback(room, "host", true, 12_000)?.code, "own_request");
  // Declined: the timer resumes with the time that was left.
  assert.equal(answerTakeback(room, "guest", false, 50_000), null);
  assert.equal(room.deadline, 70_000);
  assert.deepEqual(room.actions, ["Ahri", "Annie"]);
  // Accepted: the last action is gone and its step starts over.
  requestTakeback(room, "guest", 60_000);
  assert.equal(answerTakeback(room, "host", true, 61_000), null);
  assert.deepEqual(room.actions, ["Ahri"]);
  assert.deepEqual(turn(room), { step: 1, seat: "guest" });
  assert.equal(room.deadline, 91_000);
  assert.equal(answerTakeback(room, "guest", true, 0)?.code, "no_takeback");
});

test("takeback to an earlier step: the actions from it on go, that step starts over", () => {
  const room = started();
  for (const [i, c] of ["Ahri", "Annie", "Ashe", "Jax", "Kayle", "Zed", "Lux"].entries()) {
    const t = turn(room)!;
    assert.equal(act(room, t.seat, i, c, 0), null);
  }
  assert.equal(requestTakeback(room, "guest", 1_000, 7)?.code, "bad_step", "not played yet");
  assert.equal(requestTakeback(room, "guest", 1_000, -1)?.code, "bad_step");
  assert.equal(requestTakeback(room, "guest", 1_000, 2), null);
  assert.equal(view(room, 1_000, { host: true, guest: true }, 0).takeback_to, 2);
  assert.equal(answerTakeback(room, "host", true, 2_000), null);
  assert.deepEqual(room.actions, ["Ahri", "Annie"]);
  assert.deepEqual(turn(room), { step: 2, seat: "host" });
  assert.equal(room.deadline, 32_000);
  assert.equal(view(room, 2_000, { host: true, guest: true }, 0).takeback_to, null);
  // Back to the very start.
  requestTakeback(room, "host", 3_000, 0);
  answerTakeback(room, "guest", true, 3_000);
  assert.deepEqual(room.actions, []);
  assert.deepEqual(turn(room), { step: 0, seat: "host" });
  // A request without a step (and a room stored before steps) takes back the last action.
  act(room, "host", 0, "Ahri", 4_000);
  act(room, "guest", 1, "Annie", 4_000);
  requestTakeback(room, "host", 5_000);
  delete room.takebackTo;
  assert.equal(view(room, 5_000, { host: true, guest: true }, 0).takeback_to, 1);
  answerTakeback(room, "guest", true, 5_000);
  assert.deepEqual(room.actions, ["Ahri"]);
});

test("role phase: both send five distinct roles; a takeback goes back to the draft", () => {
  const room = started({ roles: true });
  playOut(room);
  assert.equal(room.phase, "roles");
  assert.equal(room.deadline, 60_000);
  assert.equal(submitRoles(room, "host", ["top", "top", "mid", "bot", "support"])?.code, "bad_roles");
  assert.equal(submitRoles(room, "host", ["top", "jungle", "mid", "bot"])?.code, "bad_roles");
  assert.equal(submitRoles(room, "host", ["mid", "top", "jungle", "support", "bot"]), null);
  const state = view(room, 0, { host: true, guest: true }, 0);
  assert.deepEqual(state.role_status, { host: true, guest: false });
  assert.ok(!JSON.stringify(state).includes("support"), "roles stay hidden until both sent");
  // A takeback of the last pick clears the roles sent.
  requestTakeback(room, "guest", 1_000);
  answerTakeback(room, "host", true, 2_000);
  assert.equal(room.phase, "draft");
  assert.equal(room.actions.length, 19);
  playOut(room, 100);
  submitRoles(room, "host", ["mid", "top", "jungle", "support", "bot"]);
  // Time runs out for the guest: roles in order.
  assert.equal(tick(room, 10 ** 9, Math.random), true);
  assert.equal(room.phase, "over");
  assert.deepEqual(room.history[0].roles, {
    host: ["mid", "top", "jungle", "support", "bot"],
    guest: ["top", "jungle", "mid", "bot", "support"],
  });
});

test("series with hard fearless: game 1 picks are locked for everyone, bans aren't", () => {
  const room = started({ games: 2, fearless: "hard" });
  act(room, "host", 0, "Zed", 0); // a ban
  playOut(room);
  assert.equal(room.phase, "done");
  const firstPick = room.history[0].actions[6]!;
  // Sides can be swapped between games, by the host only.
  assert.equal(swapSides(room, "guest")?.code, "not_host");
  assert.equal(swapSides(room, "host"), null);
  setReady(room, "host", true, 0);
  setReady(room, "guest", true, 0);
  assert.equal(room.game, 2);
  assert.equal(room.phase, "draft");
  // The guest is blue now and bans first.
  assert.deepEqual(turn(room), { step: 0, seat: "guest" });
  assert.equal(act(room, "guest", 0, firstPick, 0)?.code, "fearless");
  assert.equal(act(room, "guest", 0, "Zed", 0), null, "game 1 bans aren't locked");
  playOut(room, 0);
  assert.equal(room.phase, "over");
  const game2 = room.history[1].actions;
  room.history[0].actions.forEach((c, i) => {
    if (STEPS[i].action === "pick") assert.ok(!game2.includes(c), `${c} picked again`);
  });
});

test("soft fearless locks only the player's own earlier picks, and only for picks", () => {
  const room = started({ games: 2, fearless: "soft" });
  playOut(room);
  const hostPick = room.history[0].actions[6]!; // blue pick 1: the host's
  setReady(room, "host", true, 0);
  setReady(room, "guest", true, 0);
  // The host may still ban it.
  assert.equal(act(room, "host", 0, hostPick, 0), null);
  const room2 = started({ games: 2, fearless: "soft" });
  playOut(room2);
  const hostPick2 = room2.history[0].actions[6]!;
  setReady(room2, "host", true, 0);
  setReady(room2, "guest", true, 0);
  for (let i = 0; i < 6; i++) {
    const t = turn(room2)!;
    assert.equal(act(room2, t.seat, t.step, CHAMPION_LIST[150 + i], 0), null);
  }
  assert.equal(act(room2, "host", 6, hostPick2, 0)?.code, "fearless");
  act(room2, "host", 6, CHAMPION_LIST[160], 0);
  assert.equal(act(room2, "guest", 7, hostPick2, 0), null, "the other player may pick it");
});

test("leaving ends the room", () => {
  const room = started();
  leave(room);
  assert.equal(act(room, "host", 0, "Ahri", 0)?.code, "closed");
  assert.equal(view(room, 0, { host: false, guest: false }, 0).closed, "left");
  assert.equal(tick(room, 10 ** 9, Math.random), false);
});
