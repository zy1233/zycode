// A test entry for RemoteAccess.test.tsx: the "Remote access" card alone, over a stand-in daemon.
// `host.params.shown` is what the daemon answers. The buttons below the card change it: a device
// pairs, or the daemon starts again.

import { host, mount, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { createRemoteAccess } from "./remoteAccess";
import { RemoteAccessCard } from "./RemoteAccessCard";
import type { RemoteDevicesResponse } from "./types";

export interface RemoteHarnessParams {
  shown: RemoteDevicesResponse;
  /** How long a pairing link lives. */
  linkMs?: number;
  pairError?: string;
  qr?: string[];
}

function Harness() {
  const params = host.params as unknown as RemoteHarnessParams;
  let shown = params.shown;
  const epoch = signal("first");
  const connected = signal(true);
  const calls = signal<string[]>([]);
  const note = (call: string) => calls.update((prev) => [...prev, call]);
  const remote = createRemoteAccess({
    devices: async () => shown,
    pairStart: async () => {
      note("pair");
      if (params.pairError) throw new Error(params.pairError);
      return {
        link: "zycode://pair?v=1&harness",
        qr: params.qr,
        expires_at_ms: Date.now() + (params.linkMs ?? 300_000),
      };
    },
    revoke: async (id) => {
      note(`revoke ${id}`);
      shown = { ...shown, devices: shown.devices.filter((device) => device.id !== id) };
      return true;
    },
    epoch: () => epoch(),
  });
  const act = (testID: string, run: () => void) => (
    <Button testID={testID} onPress={run}>
      <Text>{testID}</Text>
    </Button>
  );
  return (
    <View class="flex-1 bg-background">
      <RemoteAccessCard
        remote={remote}
        connected={() => connected()}
        copy={async (text) => {
          note(`copy ${text}`);
          return true;
        }}
      />
      {act("harness-new-device", () => {
        const device = { id: "d2", name: "Tablet", created_at_ms: 2000, connected: true };
        shown = { ...shown, devices: [...shown.devices, device] };
      })}
      {act("harness-same-device", () => {
        shown = {
          ...shown,
          devices: shown.devices.map((device) => ({ ...device, created_at_ms: 3000 })),
        };
      })}
      {act("harness-new-epoch", () => epoch.set("second"))}
      {act("harness-disconnect", () => connected.set(false))}
      <Text testID="harness-calls">{`calls: ${calls().join(", ")}`}</Text>
    </View>
  );
}

mount(() => <Harness />);
