// Random ids, keys and tokens, and the SHA-256 the server stores instead of them.

/** Room ids and keys: no 0/o, 1/l to tell apart when read aloud or typed. */
const ALPHABET = "abcdefghijkmnpqrstuvwxyz23456789";

/** `length` characters from ALPHABET, from the system's secure random numbers. */
export function randomCode(length: number): string {
  const bytes = crypto.getRandomValues(new Uint8Array(length));
  // 256 is a multiple of the alphabet's 32 letters, so every letter is equally likely.
  return Array.from(bytes, (b) => ALPHABET[b % ALPHABET.length]).join("");
}

/** `bytes` random bytes as hex. */
export function randomHex(bytes: number): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}

export async function sha256(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

export const ROOM_ID = /^[abcdefghijkmnpqrstuvwxyz23456789]{10}$/;
export const KEY = /^[abcdefghijkmnpqrstuvwxyz23456789]{16}$/;
/** A link's code: `<room>-<key>`. */
export const LINK_CODE = /^([abcdefghijkmnpqrstuvwxyz23456789]{10})-([abcdefghijkmnpqrstuvwxyz23456789]{16})$/;
