// End-to-end tests against a running server:
//   npm run dev &      (wrangler dev --env local, which has generous rate limits)
//   npm run e2e
// Skipped without VERSUS_URL.

import { after, test } from "node:test";
import assert from "node:assert/strict";

const BASE = process.env.VERSUS_URL;
const skip = !BASE;
/** Every socket opened, closed when the tests end so Node can exit. */
const sockets: WebSocket[] = [];
after(() => {
  for (const ws of sockets) ws.close();
});
const opts = { skip, timeout: 40_000 };

const SETTINGS = {
  side: "blue",
  timers: true,
  ban_seconds: 30,
  pick_seconds: 30,
  roles: false,
  roles_seconds: 60,
  games: 1,
  fearless: "off",
};

interface Created {
  room: string;
  token: string;
  join: string;
  watch: string;
}

async function create(settings: object = SETTINGS, name = "Alice"): Promise<Created> {
  const res = await fetch(`${BASE}/v1/rooms`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ v: 1, name, settings }),
  });
  assert.equal(res.status, 201);
  return (await res.json()) as Created;
}

/** A WebSocket client that queues messages and close events for the test to await. */
class Client {
  ws: WebSocket;
  queue: unknown[] = [];
  waiters: ((m: unknown) => void)[] = [];
  closed: Promise<{ code: number; reason: string }>;

  constructor(room: string) {
    this.ws = new WebSocket(`${BASE!.replace(/^http/, "ws")}/v1/rooms/${room}/ws`);
    sockets.push(this.ws);
    this.ws.addEventListener("message", (e) => {
      const m = e.data === "pong" ? "pong" : JSON.parse(String(e.data));
      const w = this.waiters.shift();
      if (w) w(m);
      else this.queue.push(m);
    });
    this.closed = new Promise((resolve) =>
      this.ws.addEventListener("close", (e) => resolve({ code: e.code, reason: e.reason })),
    );
  }

  open(): Promise<void> {
    return new Promise((resolve, reject) => {
      this.ws.addEventListener("open", () => resolve());
      this.ws.addEventListener("error", () => reject(new Error("connect failed")));
    });
  }

  send(m: unknown): void {
    this.ws.send(typeof m === "string" ? m : JSON.stringify(m));
  }

  next(): Promise<any> {
    const m = this.queue.shift();
    if (m !== undefined) return Promise.resolve(m);
    return new Promise((resolve, reject) => {
      const waiter = (x: unknown) => {
        clearTimeout(timer);
        resolve(x);
      };
      // On timeout the waiter leaves the list, so it can't swallow a later message.
      const timer = setTimeout(() => {
        this.waiters = this.waiters.filter((w) => w !== waiter);
        reject(new Error("no message"));
      }, 5000);
      this.waiters.push(waiter);
    });
  }

  /** The next message of type `t`, skipping others. */
  async until(t: string): Promise<any> {
    for (;;) {
      const m = await this.next();
      if (typeof m === "object" && m !== null && (m as { t: string }).t === t) return m;
    }
  }

  /** Waits for a state that satisfies `ok`. */
  async state(ok: (s: any) => boolean): Promise<any> {
    for (;;) {
      const s = await this.until("state");
      if (ok(s)) return s;
    }
  }
}

async function connect(room: string, auth: object, name?: string): Promise<Client> {
  const c = new Client(room);
  await c.open();
  c.send(name === undefined ? { t: "hello", v: 1, auth } : { t: "hello", v: 1, auth, name });
  return c;
}

const keyOf = (link: string) => link.split("/").pop()!.split("-")[1];

test("rooms are created strictly", opts, async () => {
  const bad = async (body: string) =>
    (await fetch(`${BASE}/v1/rooms`, { method: "POST", body })).status;
  assert.equal(await bad("not json"), 400);
  assert.equal(await bad(JSON.stringify({ v: 2, settings: SETTINGS })), 400);
  assert.equal(await bad(JSON.stringify({ v: 1, settings: { ...SETTINGS, games: 9 } })), 400);
  assert.equal(await bad(JSON.stringify({ v: 1, settings: SETTINGS, extra: 1 })), 400);
  assert.equal(await bad("x".repeat(5000)), 413);
  assert.equal((await fetch(`${BASE}/v1/rooms`)).status, 405);
  const c = await create();
  assert.match(c.room, /^[a-z2-9]{10}$/);
  assert.match(c.token, /^[0-9a-f]{32}$/);
  assert.ok(c.join.endsWith(`/join/${c.room}-${keyOf(c.join)}`));
});

test("landing pages and unknown paths", opts, async () => {
  const c = await create();
  const code = c.join.split("/").pop();
  const page = await fetch(`${BASE}/join/${code}`);
  assert.equal(page.status, 200);
  assert.match(page.headers.get("content-security-policy") ?? "", /default-src 'none'/);
  assert.ok((await page.text()).includes(`recvrve://join/${code}`));
  assert.equal((await fetch(`${BASE}/join/<script>`)).status, 404);
  assert.equal((await fetch(`${BASE}/nothing`)).status, 404);
  assert.equal((await fetch(`${BASE}/v1/rooms/zzzzzzzzzz/ws`)).status, 426);
});

test("a draft between two players, watched", opts, async () => {
  const c = await create();
  const host = await connect(c.room, { seat: c.token });
  assert.deepEqual(await host.until("welcome"), { t: "welcome", v: 1, you: "host" });
  const guest = await connect(c.room, { join: keyOf(c.join) }, "Bob\u202E");
  const welcome = await guest.until("welcome");
  assert.equal(welcome.you, "guest");
  assert.match(welcome.token, /^[0-9a-f]{32}$/);
  // The join key works only once.
  const late = await connect(c.room, { join: keyOf(c.join) });
  assert.equal((await late.closed).code, 4002);
  const watcher = await connect(c.room, { watch: keyOf(c.watch) });
  assert.equal((await watcher.until("welcome")).you, "spectator");
  const s = await host.state((s) => s.players.guest?.name === "Bob");
  assert.deepEqual(s.sides, { blue: "host", red: "guest" });
  assert.ok(!JSON.stringify(s).includes(c.token), "no secrets in the state");

  host.send({ t: "ready", ready: true });
  guest.send({ t: "ready", ready: true });
  await host.state((s) => s.phase === "draft");
  // Out of turn, and spectators can't act.
  guest.send({ t: "act", step: 0, champion: "Ahri" });
  assert.equal((await guest.until("error")).code, "not_your_turn");
  watcher.send({ t: "act", step: 0, champion: "Ahri" });
  assert.equal((await watcher.until("error")).code, "spectator");
  host.send({ t: "act", step: 0, champion: "Ahri" });
  const after = await watcher.state((s) => s.actions.length === 1);
  assert.deepEqual(after.actions, ["Ahri"]);
  assert.ok(after.remaining_ms > 25_000);
  // A hover is never shown.
  guest.send({ t: "hover", champion: "Zed" });
  guest.send({ t: "act", step: 1, champion: null });
  const s2 = await host.state((s) => s.actions.length === 2);
  assert.ok(!JSON.stringify(s2).includes("Zed"));
  // Takeback: asked, answered, gone.
  host.send({ t: "takeback" });
  assert.equal((await guest.state((s) => s.takeback === "host")).remaining_ms, null);
  guest.send({ t: "answer", accept: true });
  assert.deepEqual((await host.state((s) => s.takeback === null)).actions, ["Ahri"]);
  // Back further: to step 1, undoing two actions.
  guest.send({ t: "act", step: 1, champion: "Annie" });
  await host.state((s) => s.actions.length === 2);
  host.send({ t: "act", step: 2, champion: "Ashe" });
  await guest.state((s) => s.actions.length === 3);
  guest.send({ t: "takeback", to: 3 });
  assert.equal((await guest.until("error")).code, "bad_step");
  guest.send({ t: "takeback", to: 1 });
  assert.equal((await host.state((s) => s.takeback === "guest")).takeback_to, 1);
  host.send({ t: "answer", accept: true });
  const back = await guest.state((s) => s.takeback === null);
  assert.deepEqual(back.actions, ["Ahri"]);
  assert.equal(back.takeback_to, null);
  // The guest reconnects with its token; the old connection is replaced.
  const again = await connect(c.room, { seat: welcome.token });
  assert.equal((await again.until("welcome")).you, "guest");
  assert.equal((await guest.closed).code, 4003);
  // Leaving ends the room for everyone.
  host.send({ t: "leave" });
  assert.equal((await again.state((s) => s.closed === "left")).closed, "left");
  assert.equal((await watcher.closed).code, 1000);
  // The ended room takes no more connections.
  const gone = new Client(c.room);
  await assert.rejects(gone.open());
});

test("bad hellos and malformed messages close the connection", opts, async () => {
  const c = await create();
  const close = async (first: unknown) => {
    const x = new Client(c.room);
    await x.open();
    x.send(first);
    return (await x.closed).code;
  };
  assert.equal(await close({ t: "ready", ready: true }), 1008);
  assert.equal(await close({ t: "hello", v: 2, auth: { seat: c.token } }), 4004);
  assert.equal(await close({ t: "hello", v: 1, auth: { seat: "0".repeat(32) } }), 4001);
  assert.equal(await close({ t: "hello", v: 1, auth: { watch: c.token } }), 4001);
  assert.equal(await close({ t: "hello", v: 1, auth: { seat: c.token, watch: "x" } }), 1008);
  assert.equal(await close({ t: "hello", v: 1, auth: { seat: c.token }, admin: true }), 1008);
  assert.equal(await close("not json"), 1008);
  assert.equal(await close("x".repeat(3000)), 1008);
  // After hello: unknown fields or types close it too; ping always works.
  const host = await connect(c.room, { seat: c.token });
  await host.until("welcome");
  host.send("ping");
  while ((await host.next()) !== "pong") {
    // States sent before the pong.
  }
  host.send({ t: "ready", ready: "yes" });
  assert.equal((await host.closed).code, 1008);
});

test("a flood of messages is refused, then closed", opts, async () => {
  const c = await create();
  const host = await connect(c.room, { seat: c.token });
  await host.until("welcome");
  for (let i = 0; i < 45; i++) host.send({ t: "swap" });
  assert.equal((await host.until("error")).code, "slow_down");
  assert.equal((await host.closed).code, 1008);
});

test("time runs out: the ban becomes no ban (waits about 10 s)", opts, async () => {
  const c = await create({ ...SETTINGS, ban_seconds: 10 });
  const host = await connect(c.room, { seat: c.token });
  const guest = await connect(c.room, { join: keyOf(c.join) });
  await guest.until("welcome");
  host.send({ t: "ready", ready: true });
  guest.send({ t: "ready", ready: true });
  await host.state((s) => s.phase === "draft");
  const started = Date.now();
  const s = await (async () => {
    for (;;) {
      try {
        return await host.state((s) => s.actions.length === 1);
      } catch {
        if (Date.now() - started > 20_000) throw new Error("no timeout");
      }
    }
  })();
  assert.deepEqual(s.actions, [null]);
  assert.ok(Date.now() - started >= 9_000);
  host.send({ t: "leave" });
});
