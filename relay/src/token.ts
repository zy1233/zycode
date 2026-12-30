// From the token that a side shows to its room:
//
//   token of the desk (random) --SHA-256--> token of a device --SHA-256--> name of the room
//
// So the relay keeps no secret, and the name of a room opens nothing.

/** 32 bytes as base64url. The last character has 2 bits that must be 0. */
const TOKEN = /^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$/;

async function derive(label: string, token: string): Promise<string> {
  const secret = Uint8Array.fromBase64(token, { alphabet: "base64url" });
  const name = new TextEncoder().encode(`${label}\0`);
  const input = new Uint8Array(name.length + secret.length);
  input.set(name);
  input.set(secret, name.length);
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", input));
  return hash.toBase64({ alphabet: "base64url", omitPadding: true });
}

/** The token in the `Authorization` header, or `null` when there is none that can be one. */
export function bearer(request: Request): string | null {
  const [, token] = /^Bearer (.*)$/.exec(request.headers.get("Authorization") ?? "") ?? [];
  return token !== undefined && TOKEN.test(token) ? token : null;
}

export const deviceToken = (desk: string) => derive("zycode relay device v1", desk);

export const roomOfDevice = (device: string) => derive("zycode relay room v1", device);

export const roomOfDesk = async (desk: string) => roomOfDevice(await deviceToken(desk));

/** Whether the owner of this relay allows the room: `ROOMS` in wrangler.jsonc. */
export function isAllowed(room: string, rooms: string): boolean {
  const allowed = rooms.split(/[\s,]+/);
  return allowed.includes("*") || allowed.includes(room);
}
