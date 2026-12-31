// The sessions of a computer.
import { computed, effect, lifecycle, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "nsh/i18n";
import { type Backend, reason } from "./backend";
import { Action, Header, Problem } from "./parts";

export function ComputerPage(props: {
  backend: Backend;
  computer: string;
  back: () => void;
  open: (session: string, title: string) => void;
}) {
  const sessions = computed(async () => props.backend.sessions(props.computer));
  const problem = signal<string | null>(null);
  const starting = signal<string | null>(null);
  const choosing = signal(false);
  const forgetting = signal(false);
  /** The phone knows no other folders of the computer. */
  const folders = () => [...new Set((sessions() ?? []).map((session) => session.cwd))];

  let away = false;
  effect(() => {
    if (lifecycle() === "background") away = true;
    else if (away && lifecycle() === "active") {
      away = false;
      void sessions.refetch();
    }
  });

  const start = async (cwd: string) => {
    problem.set(null);
    starting.set(cwd);
    try {
      props.open(await props.backend.start(props.computer, cwd), t("sessions.new"));
    } catch (error) {
      problem.set(reason(error));
    } finally {
      starting.set(null);
    }
  };
  const forget = async () => {
    try {
      await props.backend.forget(props.computer);
      props.back();
    } catch (error) {
      problem.set(reason(error));
    }
  };

  return (
    <View class="flex-1">
      <Header
        title={props.computer}
        subtitle={sessions.loading() ? t("link.connecting") : undefined}
        back={props.back}
      />
      <Scroll
        class="flex-1"
        contentClass="gap-3 p-4"
        refreshing={sessions.loading() && sessions() !== undefined}
        onRefresh={() => void sessions.refetch()}
      >
        <Problem text={problem() ?? (sessions.error() ? reason(sessions.error()) : null)} />
        {sessions.error() ? (
          <Action
            testID="again"
            look="primary"
            label={t("again")}
            onPress={() => void sessions.refetch()}
          />
        ) : null}
        {folders().length > 0 && !choosing() ? (
          <Action
            testID="new-session"
            look="primary"
            label={t("sessions.new")}
            onPress={() => choosing.set(true)}
          />
        ) : null}
        {choosing() ? (
          <Text class="text-sm text-muted-foreground">{t("sessions.where")}</Text>
        ) : null}
        {choosing()
          ? folders().map((cwd) => (
              <Action
                testID={`start-${cwd}`}
                label={cwd}
                busy={starting() === cwd}
                disabled={starting() !== null}
                onPress={() => void start(cwd)}
              />
            ))
          : null}
        {(sessions() ?? []).map((session) => (
          <Button
            testID={`session-${session.id}`}
            onPress={() => props.open(session.id, session.title)}
            class="min-h-14 justify-center gap-0.5 rounded-xl border border-border bg-card px-4 py-3 active:bg-accent"
          >
            <Text class="line-clamp-2 text-base font-medium text-foreground">
              {session.title || t("sessions.untitled")}
            </Text>
            <Text class="line-clamp-1 text-xs text-muted-foreground">{session.cwd}</Text>
            {session.busy ? (
              <Text class="text-xs font-medium text-primary">{t("sessions.busy")}</Text>
            ) : null}
          </Button>
        ))}
        {sessions()?.length === 0 ? (
          <Text class="text-base text-foreground">{t("sessions.none")}</Text>
        ) : null}
        <View class="pt-6 gap-3">
          {forgetting() ? (
            <Text class="text-sm text-muted-foreground">{t("forget.what")}</Text>
          ) : null}
          <Action
            testID={forgetting() ? "forget-yes" : "forget"}
            look="danger"
            label={forgetting() ? t("forget.yes") : t("forget.title")}
            onPress={() => (forgetting() ? void forget() : forgetting.set(true))}
          />
        </View>
      </Scroll>
    </View>
  );
}
