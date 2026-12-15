// A test entry for Updater.test.tsx: the update banner and Settings' "Updates" card alone,
// with no daemon. `nsh/updater` is replaced by the test (`open(..., { modules })`); stopping the
// daemon answers with the outcomes the test lists in `host.params.stopOutcomes`, in order, and
// the forces it was called with show in `id:harness-stop-calls`.

import { host, mount, signal, Text, View } from "nsh";
import { createUpdater, type DaemonStopOutcome } from "./updater";
import { UpdateBanner, UpdateSettingsCard } from "./UpdatePanel";

function Harness() {
  const params = host.params as { stopOutcomes?: DaemonStopOutcome[] };
  const outcomes = [...(params.stopOutcomes ?? [])];
  const calls = signal<boolean[]>([]);
  const updater = createUpdater({
    stopDaemon: async (force) => {
      calls.update((prev) => [...prev, force]);
      const next = outcomes.shift();
      if (!next) throw new Error("no daemon in the harness");
      return next;
    },
  });
  void updater.start();
  return (
    <View class="flex-1 bg-background">
      <UpdateBanner updater={updater} />
      <UpdateSettingsCard updater={updater} />
      <Text testID="harness-stop-calls">{`stop calls: ${calls().join(",")}`}</Text>
    </View>
  );
}

mount(() => <Harness />);
