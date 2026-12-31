// The test of a long answer: 60 pieces of text in a second, 2,000 lines. It needs no computer. It
// shows how smooth the screen is, and the memory after each run.
import { cleanup, effect, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { Backend } from "./backend";
import { follow } from "./follow";
import { type Frames, frames } from "./frames";
import { Action, Header } from "./parts";
import { Timeline } from "./Timeline";

interface Run extends Frames {
  /** The memory of the app after the run, in bytes. */
  memory: number;
}

export function RehearsalPage(props: { backend: Backend; back: () => void }) {
  const runs = signal<Run[]>([]);
  /** One more for each run: a new number makes a new session. */
  const run = signal(1);
  const running = signal(true);

  return (
    <View class="flex-1">
      <Header title={t("rehearsal.title")} subtitle={t("rehearsal.scroll")} back={props.back} />
      {[run()].map(() => (
        <Answer
          backend={props.backend}
          done={(measured) => {
            running.set(false);
            runs.update((before) => [...before, { ...measured, memory: props.backend.memory() }]);
          }}
        />
      ))}
      <View class="gap-1 border-t border-border p-3">
        {runs().map((one, index) => (
          <Text testID={`run-${index + 1}`} class="text-xs text-foreground">
            {t("rehearsal.run", { run: index + 1, ...inWords(one) })}
          </Text>
        ))}
        <Action
          testID="run-again"
          label={running() ? t("rehearsal.running") : t("rehearsal.again")}
          disabled={running()}
          onPress={() => {
            running.set(true);
            run.update((last) => last + 1);
          }}
        />
      </View>
    </View>
  );
}

function Answer(props: { backend: Backend; done: (measured: Frames) => void }) {
  const { rows, status } = follow(props.backend.rehearse());
  const measure = frames();
  let writes = false;
  effect(() => {
    const ended = writes && !status().busy;
    writes = status().busy;
    if (ended) queueMicrotask(() => props.done(measure()));
  });
  cleanup(measure);
  return <Timeline rows={rows()} />;
}

function inWords(run: Run) {
  return {
    rate: run.rate.toFixed(0),
    slow: (run.slow * 100).toFixed(1),
    worst: run.worst.toFixed(0),
    memory: (run.memory / 1024 / 1024).toFixed(0),
  };
}
