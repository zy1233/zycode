// A session: its messages, its questions, and the text that the user writes.
import { type InputRef, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { t } from "nsh/i18n";
import { ApprovalCard } from "./ApprovalCard";
import { reason, type Watch } from "./backend";
import { follow } from "./follow";
import { MobileAvatar } from "./MobileAvatar";
import { Action, Header, Problem } from "./parts";
import { Timeline } from "./Timeline";
import type { Status } from "./types";

export function SessionPage(props: { watch: Watch; title: string; back: () => void }) {
  const watch = props.watch;
  const { rows, status, took } = follow(watch);
  const problem = signal<string | null>(null);

  const why = () => {
    const link = status().link;
    return link.state === "offline" ? link.why : null;
  };

  const stop = async () => {
    try {
      await watch.stop();
    } catch (error) {
      problem.set(reason(error));
    }
  };

  return (
    <View class="flex-1">
      <Header
        title={props.title}
        subtitle={stateOf(status(), took())}
        back={props.back}
        leading={<MobileAvatar status={status()} />}
      >
        {status().busy ? (
          <Action testID="stop" look="danger" label={t("session.stop")} onPress={() => void stop()} />
        ) : null}
      </Header>
      <Timeline
        rows={rows()}
        empty={status().link.state === "online" ? t("session.empty") : undefined}
      />
      <View class="min-h-0 shrink gap-2 px-3">
        <Problem text={problem() ?? why() ?? status().error} />
        {status()
          .approvals.slice(0, 1)
          .map((approval) => (
            <ApprovalCard
              approval={approval}
              more={status().approvals.length - 1}
              answer={(option, title) => watch.answer(approval.request_id, option, title)}
            />
          ))}
      </View>
      <Composer
        send={async (text) => {
          problem.set(null);
          try {
            await watch.send(text);
            return true;
          } catch (error) {
            problem.set(reason(error));
            return false;
          }
        }}
      />
    </View>
  );
}

export function stateOf(status: Status, took: number | null): string {
  const link = status.link;
  if (link.state === "connecting") return t("link.connecting");
  if (link.state === "offline") {
    return t(link.retry ? "link.again" : "link.offline");
  }
  const seconds = took === null ? "" : ` (${(took / 1000).toFixed(1)} s)`;
  const parts = [t(status.busy ? "link.busy" : "link.online") + seconds, status.model, status.cwd];
  return parts.filter(Boolean).join(" · ");
}

/**
 * The Enter key makes a new line, and it also takes a word from an input method. So only the button
 * sends. Many keyboards compose each word that the user writes, and `text` does not have that word
 * yet: the button ends the composition first, so that it sends what the field shows.
 */
function Composer(props: { send: (text: string) => Promise<boolean> }) {
  const text = signal("");
  const sending = signal(false);
  const composing = signal(false);
  /** The user pressed the button while a word was composed. */
  let wanted = false;
  let field: InputRef | null = null;

  const press = () => {
    wanted = composing();
    if (wanted) field?.commitComposition();
    else void send();
  };
  const send = async () => {
    const written = text();
    if (sending() || written.trim() === "") return;
    sending.set(true);
    const sent = await props.send(written.trim());
    sending.set(false);
    // The user can write more in the meantime.
    if (sent) text.update((now) => (now.startsWith(written) ? now.slice(written.length) : now));
  };

  return (
    <View class="flex-row items-end gap-2 border-t border-border p-3">
      <Input
        testID="composer"
        ref={(node) => {
          field = node;
        }}
        class="flex-1 max-h-40 min-h-12 rounded-xl border border-input bg-card px-4 py-3 text-base text-foreground"
        multiline
        submitBehavior="newline"
        // A capital letter changes a path or a command.
        autoCapitalize="none"
        placeholder={t("session.write")}
        value={text()}
        onChange={({ value }) => text.set(value)}
        onCompositionChange={(now) => {
          composing.set(now.composing);
          if (now.composing || !wanted) return;
          wanted = false;
          void send();
        }}
      />
      <Action
        testID="send"
        look="primary"
        label={t("session.send")}
        busy={sending()}
        disabled={text().trim() === "" && !composing()}
        onPress={press}
      />
    </View>
  );
}
