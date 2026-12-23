// Paired devices (Phase 4, step C1; docs/specs/2026-12-22-phase4-remote-protocol-design.md,
// sections 3 and 6): what the card in Settings shows, with no UI in it. The daemon sends no event
// when a device pairs, so the card asks for the list again and again while it is on the screen.

import { batch, signal } from "nsh";
import type { PairStartResponse, RemoteDevice, RemoteDevicesResponse } from "./types";

/** The calls to the daemon: the real client, or a test's stand-in. */
export interface RemoteBackend {
  devices(): Promise<RemoteDevicesResponse>;
  pairStart(): Promise<PairStartResponse>;
  /** `false`: no device has this id. */
  revoke(id: string): Promise<boolean>;
  /** Another value after each start of the daemon, which forgets the pairing link. */
  epoch(): string;
}

export type RemoteNotice =
  | { kind: "paired" | "revoked"; name: string }
  | { kind: "expired" }
  | { kind: "error"; text: string };

/** A device that pairs again keeps its id, and gets a new time. */
const keyOf = (device: RemoteDevice) => `${device.id} ${device.created_at_ms}`;

export function createRemoteAccess(backend: RemoteBackend) {
  const shown = signal<RemoteDevicesResponse | null>(null);
  const notice = signal<RemoteNotice | null>(null);
  const pairing = signal<{ made: PairStartResponse; known: string[]; epoch: string } | null>(null);

  const fail = (err: unknown) =>
    notice.set({ kind: "error", text: err instanceof Error ? err.message : String(err) });

  const link = () => {
    const now = pairing();
    return now && now.epoch === backend.epoch() ? now.made : null;
  };

  /** Asks the daemon, and ends the pairing when a new device is there or the time is over. */
  const refresh = async () => {
    let list: RemoteDevicesResponse;
    try {
      list = await backend.devices();
    } catch (err) {
      shown.set(null);
      fail(err);
      return;
    }
    batch(() => {
      shown.set(list);
      if (notice()?.kind === "error") notice.set(null);
      const open = pairing();
      if (!open) return;
      const added = list.devices.find((device) => !open.known.includes(keyOf(device)));
      if (added) {
        pairing.set(null);
        notice.set({ kind: "paired", name: added.name });
      } else if (Date.now() >= open.made.expires_at_ms) {
        pairing.set(null);
        notice.set({ kind: "expired" });
      }
    });
  };

  const pair = async () => {
    try {
      const before = await backend.devices();
      const made = await backend.pairStart();
      batch(() => {
        shown.set(before);
        notice.set(null);
        pairing.set({ made, known: before.devices.map(keyOf), epoch: backend.epoch() });
      });
    } catch (err) {
      fail(err);
    }
  };

  const revoke = async (device: RemoteDevice) => {
    try {
      await backend.revoke(device.id);
    } catch (err) {
      fail(err);
      return;
    }
    await refresh();
    notice.set({ kind: "revoked", name: device.name });
  };

  return { shown, notice, link, refresh, pair, revoke };
}

export type RemoteAccess = ReturnType<typeof createRemoteAccess>;
