// What the screens need from the phone. The app has `device.ts`; the tests have a stand-in.
import type { Change, Listed } from "./types";

export interface Backend {
  /** The names of the paired computers. */
  computers(): Promise<string[]>;
  /** The computer that a pairing link names. Throws when it is no pairing link. */
  computerOf(link: string): string;
  /** Resolves with the name of the computer on this phone. */
  pair(link: string): Promise<string>;
  forget(computer: string): Promise<void>;
  sessions(computer: string): Promise<Listed[]>;
  /** Resolves with the id of the new session. */
  start(computer: string, cwd: string): Promise<string>;
  /**
   * Takes a photo. `null`: the user closed the camera. `""`: no pairing link in the photo. The
   * `code` of the error is `no-camera`, `no-permission`, or none.
   */
  scan(): Promise<string | null>;
  /** The text on the clipboard. */
  paste(): Promise<string>;
  watch(computer: string, session: string): Watch;
  /** The test of a long answer. */
  rehearse(): Watch;
  /** The memory of the app, in bytes. */
  memory(): number;
}

/** A session on the screen. */
export interface Watch {
  /** Resolves with what changed, and with `null` after `close`. */
  next(): Promise<Change | null>;
  /** The user looks at the app again: connect now. */
  wake(): void;
  send(text: string): Promise<void>;
  stop(): Promise<void>;
  /**
   * Asks the owner of the phone, then answers. Resolves with `false` when somebody answered before.
   * The `code` of the error is `cancelled`, `no-screen-lock`, `gone`, or none.
   */
  answer(request: string, option: string, title: string): Promise<boolean>;
  close(): void;
}

export function reason(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** The `code` that the Rust side gave the error. */
export function codeOf(error: unknown): string | undefined {
  return (error as { code?: string } | null)?.code;
}
