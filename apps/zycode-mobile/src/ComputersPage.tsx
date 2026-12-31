// The first page: the paired computers, and how to pair one.
import { computed, Scroll, signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "nsh/i18n";
import { type Backend, codeOf, reason } from "./backend";
import { Action, Header, Problem } from "./parts";

export function ComputersPage(props: {
  backend: Backend;
  open: (computer: string) => void;
  /** Shows the user what a pairing link names. */
  offer: (link: string) => void;
  rehearse: () => void;
}) {
  const known = computed(async () => props.backend.computers());
  const problem = signal<string | null>(null);
  const scanning = signal(false);

  const scan = async () => {
    problem.set(null);
    scanning.set(true);
    try {
      const link = await props.backend.scan();
      if (link === "") problem.set(t("pair.noCode"));
      else if (link !== null) props.offer(link);
    } catch (error) {
      const code = codeOf(error);
      if (code === "no-camera") problem.set(t("pair.noCamera"));
      else if (code === "no-permission") problem.set(t("pair.noPermission"));
      else problem.set(reason(error));
    } finally {
      scanning.set(false);
    }
  };
  const paste = async () => {
    problem.set(null);
    try {
      const link = (await props.backend.paste()).trim();
      if (link) props.offer(link);
      else problem.set(t("pair.emptyClipboard"));
    } catch (error) {
      problem.set(reason(error));
    }
  };

  return (
    <View class="flex-1">
      <Header title={t("computers.title")} />
      <Scroll class="flex-1" contentClass="gap-3 p-4">
        {(known() ?? []).map((computer) => (
          <Button
            testID={`computer-${computer}`}
            onPress={() => props.open(computer)}
            class="min-h-14 justify-center rounded-xl border border-border bg-card px-4 py-3 active:bg-accent"
          >
            <Text class="text-base font-medium text-foreground">{computer}</Text>
          </Button>
        ))}
        {known()?.length === 0 ? (
          <Text class="text-base text-foreground">{t("computers.none")}</Text>
        ) : null}
        <Text class="text-sm text-muted-foreground">{t("pair.how")}</Text>
        <Action
          testID="scan"
          look="primary"
          label={t("pair.scan")}
          busy={scanning()}
          onPress={() => void scan()}
        />
        <Action testID="paste" label={t("pair.paste")} onPress={() => void paste()} />
        <Problem text={problem() ?? (known.error() ? reason(known.error()) : null)} />
        <Text class="pt-6 text-sm text-muted-foreground">{t("rehearsal.why")}</Text>
        <Action testID="rehearse" label={t("rehearsal.title")} onPress={() => props.rehearse()} />
      </Scroll>
    </View>
  );
}
