// One room: a Durable Object holding the draft (see draft.ts) and the WebSockets of its
// players and spectators. It uses the WebSocket Hibernation API, so an idle room costs
// nothing: its state lives in storage and each socket's role in its attachment.

import { DurableObject } from "cloudflare:workers";

import {
  act,
  answerTakeback,
  cleanName,
  hasOnlyKeys,
  join,
  leave,
  newRoom,
  type Refusal,
  requestTakeback,
  type Room as Draft,
  type Seat,
  type Settings,
  setHover,
  setReady,
  submitRoles,
  swapSides,
  tick,
  view,
} from "./draft.ts";
import { randomHex, sha256 } from "./secrets.ts";

/** Hashes of the room's secrets (see the protocol): only hashes are stored. */
export interface Secrets {
  host: string;
  guest: string | null;
  join: string;
  watch: string;
}

interface Stored {
  draft: Draft;
  secrets: Secrets;
  /** Last request that changed something (ms); the room ends EXPIRY_MS after it. */
  active: number;
}

/** What a socket is, kept in its attachment so it survives hibernation. */
interface Attachment {
  kind: "pending" | Seat | "spectator";
  /** Rate limiting: messages in the current window, and when the window started. */
  count: number;
  window: number;
}

export interface Env {
  ROOMS: DurableObjectNamespace<Room>;
}

const EXPIRY_MS = 6 * 60 * 60 * 1000;
const MAX_MESSAGE = 2048;
const MAX_SPECTATORS = 20;
const RATE_WINDOW_MS = 10_000;
const RATE_LIMIT = 20;
/** Past this many messages in one window the socket is closed. */
const RATE_CLOSE = 40;
/** A socket must say hello within this time. */
const HELLO_MS = 15_000;
/** Sockets per room at most, pending ones included. */
const MAX_SOCKETS = 2 + MAX_SPECTATORS + 8;

export const CLOSE = {
  ended: 1000,
  violation: 1008,
  denied: 4001,
  seatTaken: 4002,
  replaced: 4003,
  version: 4004,
  full: 4005,
} as const;

export class Room extends DurableObject<Env> {
  private stored: Stored | null = null;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    ctx.blockConcurrencyWhile(async () => {
      this.stored = (await ctx.storage.get<Stored>("room")) ?? null;
    });
  }

  /** Sets the room up (from the Worker's room creation). False if the id is taken. */
  async init(settings: Settings, hostName: string, secrets: Secrets): Promise<boolean> {
    if (this.stored) return false;
    this.stored = { draft: newRoom(settings, hostName), secrets, active: Date.now() };
    await this.save();
    return true;
  }

  async fetch(request: Request): Promise<Response> {
    if (!this.stored || this.stored.draft.closed) {
      return new Response("No such room.", { status: 404 });
    }
    if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("Expected a WebSocket.", { status: 426 });
    }
    this.closeSilent();
    if (this.ctx.getWebSockets().length >= MAX_SOCKETS) {
      return new Response("Room is full.", { status: 503 });
    }
    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    this.ctx.acceptWebSocket(server);
    const attachment: Attachment = { kind: "pending", count: 0, window: Date.now() };
    server.serializeAttachment(attachment);
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): Promise<void> {
    const att = ws.deserializeAttachment() as Attachment;
    // Rate limit, per connection.
    const now = Date.now();
    if (now - att.window >= RATE_WINDOW_MS) {
      att.window = now;
      att.count = 0;
    }
    att.count += 1;
    ws.serializeAttachment(att);
    if (att.count > RATE_CLOSE) return ws.close(CLOSE.violation, "Too many messages.");
    if (att.count > RATE_LIMIT) {
      return this.send(ws, { t: "error", code: "slow_down", message: "Too many messages." });
    }
    if (typeof message !== "string" || message.length > MAX_MESSAGE) {
      return ws.close(CLOSE.violation, "Messages are JSON text of at most 2 KiB.");
    }
    let msg: unknown;
    try {
      msg = JSON.parse(message);
    } catch {
      return ws.close(CLOSE.violation, "Not JSON.");
    }
    if (typeof msg !== "object" || msg === null || Array.isArray(msg)) {
      return ws.close(CLOSE.violation, "Not a message.");
    }
    const m = msg as Record<string, unknown>;
    if (att.kind === "pending") return this.hello(ws, att, m);
    if (att.kind === "spectator") {
      return this.send(ws, { t: "error", code: "spectator", message: "Spectators only watch." });
    }
    const refusal = this.request(att.kind, m, now);
    if (refusal === "violation") return ws.close(CLOSE.violation, "Malformed message.");
    if (refusal) return this.send(ws, { t: "error", ...refusal });
    await this.changed(now);
  }

  async webSocketClose(ws: WebSocket, code: number): Promise<void> {
    try {
      ws.close(code === 1005 || code === 1006 ? 1000 : code);
    } catch {
      // Already closed.
    }
    this.broadcast(ws);
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    this.broadcast(ws);
  }

  async alarm(): Promise<void> {
    if (!this.stored) return;
    const now = Date.now();
    const { draft } = this.stored;
    if (draft.closed || now >= this.stored.active + EXPIRY_MS) {
      if (!draft.closed) draft.closed = "expired";
      this.broadcast();
      for (const ws of this.ctx.getWebSockets()) ws.close(CLOSE.ended, "The room has ended.");
      this.stored = null;
      await this.ctx.storage.deleteAll();
      return;
    }
    if (tick(draft, now, Math.random)) {
      await this.save();
      this.broadcast();
    }
    await this.schedule();
  }

  // -------------------------------------------------------------------------------------

  /** The first message: who this socket is. */
  private async hello(ws: WebSocket, att: Attachment, m: Record<string, unknown>) {
    const stored = this.stored!;
    if (m.t !== "hello" || !hasOnlyKeys(m, ["t", "v", "auth"], ["name"])) {
      return ws.close(CLOSE.violation, "The first message must be hello.");
    }
    if (m.v !== 1) return ws.close(CLOSE.version, "Protocol version 1 only.");
    const name = cleanName(m.name);
    const auth = m.auth;
    if (name === null || typeof auth !== "object" || auth === null || Array.isArray(auth)) {
      return ws.close(CLOSE.violation, "Malformed hello.");
    }
    const a = auth as Record<string, unknown>;
    const [kind] = Object.keys(a);
    const secret = a[kind];
    if (Object.keys(a).length !== 1 || typeof secret !== "string" || secret.length > 64) {
      return ws.close(CLOSE.violation, "Malformed hello.");
    }
    const hash = await sha256(secret);
    let token: string | undefined;
    if (kind === "seat") {
      const seat: Seat | null =
        hash === stored.secrets.host ? "host" : hash === stored.secrets.guest ? "guest" : null;
      if (!seat) return ws.close(CLOSE.denied, "Unknown seat token.");
      // A newer connection replaces the older one.
      for (const other of this.sockets(seat)) {
        other.close(CLOSE.replaced, "Connected again elsewhere.");
      }
      att.kind = seat;
      if (name) stored.draft.names[seat] = name;
    } else if (kind === "join") {
      if (hash !== stored.secrets.join) return ws.close(CLOSE.denied, "Unknown join key.");
      if (stored.draft.guestJoined) return ws.close(CLOSE.seatTaken, "Someone already joined.");
      token = randomHex(16);
      stored.secrets.guest = await sha256(token);
      join(stored.draft, name);
      att.kind = "guest";
    } else if (kind === "watch") {
      if (hash !== stored.secrets.watch) return ws.close(CLOSE.denied, "Unknown watch key.");
      if (this.sockets("spectator").length >= MAX_SPECTATORS) {
        return ws.close(CLOSE.full, "Too many spectators.");
      }
      att.kind = "spectator";
    } else {
      return ws.close(CLOSE.violation, "Malformed hello.");
    }
    ws.serializeAttachment(att);
    const welcome: Record<string, unknown> = { t: "welcome", v: 1, you: att.kind };
    if (token) welcome.token = token;
    this.send(ws, welcome);
    if (att.kind === "spectator") {
      this.send(ws, this.state());
    } else {
      await this.changed(Date.now());
    }
  }

  /** A player's request: null when done, a refusal, or "violation" when malformed. */
  private request(seat: Seat, m: Record<string, unknown>, now: number): Refusal | null | "violation" {
    const draft = this.stored!.draft;
    switch (m.t) {
      case "ready":
        if (!hasOnlyKeys(m, ["t", "ready"]) || typeof m.ready !== "boolean") return "violation";
        return setReady(draft, seat, m.ready, now);
      case "swap":
        if (!hasOnlyKeys(m, ["t"])) return "violation";
        return swapSides(draft, seat);
      case "hover":
        if (!hasOnlyKeys(m, ["t", "champion"])) return "violation";
        return setHover(draft, seat, m.champion);
      case "act": {
        if (!hasOnlyKeys(m, ["t", "step", "champion"])) return "violation";
        const { step, champion } = m;
        if (typeof step !== "number" || !Number.isInteger(step) || step < 0 || step > 19) {
          return "violation";
        }
        if (champion !== null && typeof champion !== "string") return "violation";
        return act(draft, seat, step, champion, now);
      }
      case "takeback": {
        if (!hasOnlyKeys(m, ["t"], ["to"])) return "violation";
        const { to } = m;
        if (to === undefined) return requestTakeback(draft, seat, now);
        if (typeof to !== "number" || !Number.isInteger(to) || to < 0 || to > 19) {
          return "violation";
        }
        return requestTakeback(draft, seat, now, to);
      }
      case "answer":
        if (!hasOnlyKeys(m, ["t", "accept"]) || typeof m.accept !== "boolean") return "violation";
        return answerTakeback(draft, seat, m.accept, now);
      case "roles":
        if (!hasOnlyKeys(m, ["t", "roles"])) return "violation";
        return submitRoles(draft, seat, m.roles);
      case "leave":
        if (!hasOnlyKeys(m, ["t"])) return "violation";
        leave(draft);
        return null;
      default:
        return "violation";
    }
  }

  /** After a change: store it, tell everyone, set the next alarm; an ended room closes. */
  private async changed(now: number): Promise<void> {
    const stored = this.stored!;
    stored.active = now;
    await this.save();
    this.broadcast();
    if (stored.draft.closed) {
      for (const ws of this.ctx.getWebSockets()) ws.close(CLOSE.ended, "The room has ended.");
    }
    await this.schedule();
  }

  /** The next alarm: the current deadline or expiry, whichever is first (an ended room
   *  is cleared up right away). */
  private async schedule(): Promise<void> {
    if (!this.stored) return;
    const { draft, active } = this.stored;
    const at = draft.closed
      ? Date.now()
      : Math.min(draft.deadline ?? Number.POSITIVE_INFINITY, active + EXPIRY_MS);
    await this.ctx.storage.setAlarm(at);
  }

  private async save(): Promise<void> {
    await this.ctx.storage.put("room", this.stored);
  }

  /** The room's sockets of `kind`, leaving out `gone` (one that is closing). */
  private sockets(kind: Attachment["kind"], gone?: WebSocket): WebSocket[] {
    return this.ctx
      .getWebSockets()
      .filter(
        (ws) => ws !== gone && (ws.deserializeAttachment() as Attachment | null)?.kind === kind,
      );
  }

  /** Closes sockets that never said hello. */
  private closeSilent(): void {
    const now = Date.now();
    for (const ws of this.sockets("pending")) {
      const att = ws.deserializeAttachment() as Attachment;
      if (now - att.window >= HELLO_MS) ws.close(CLOSE.violation, "No hello.");
    }
  }

  private state(gone?: WebSocket) {
    const online = {
      host: this.sockets("host", gone).length > 0,
      guest: this.sockets("guest", gone).length > 0,
    };
    return view(this.stored!.draft, Date.now(), online, this.sockets("spectator", gone).length);
  }

  /** Sends the state to every player and spectator (but `gone`). */
  private broadcast(gone?: WebSocket): void {
    if (!this.stored) return;
    const text = JSON.stringify(this.state(gone));
    for (const ws of this.ctx.getWebSockets()) {
      if (ws === gone) continue;
      const att = ws.deserializeAttachment() as Attachment | null;
      if (att && att.kind !== "pending") {
        try {
          ws.send(text);
        } catch {
          // Closing; it is gone from the list next time.
        }
      }
    }
  }

  private send(ws: WebSocket, msg: unknown): void {
    try {
      ws.send(JSON.stringify(msg));
    } catch {
      // Closing.
    }
  }
}
