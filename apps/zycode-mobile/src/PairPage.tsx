// A pairing link waits for the word of the user.
import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { type Backend, reason } from "./backend";
import { Action, Header, Problem } from "./parts";

export function PairPage(props: {
  backend: Backend;
  link: string;
  back: () => void;
  paired: (computer: string) => void;
}) {
  const busy = signal(false);
  const problem = signal<string | null>(null);
  let computer: string | null = null;
  try {
    computer = props.backend.computerOf(props.link);
  } catch (error) {
    problem.set(reason(error));
  }

  const pair = async () => {
    problem.set(null);
    busy.set(true);
    try {
      props.paired(await props.backend.pair(props.link));
    } catch (error) {
      problem.set(reason(error));
      busy.set(false);
    }
  };

  return (
    <View class="flex-1">
      <Header title={t("pair.title")} back={props.back} />
      <View class="gap-3 p-4">
        {computer === null ? null : (
          <Text testID="pair-with" class="text-lg font-semibold text-foreground">
            {t("pair.with", { computer })}
          </Text>
        )}
        {computer === null ? null : (
          <Text class="text-sm text-muted-foreground">{t("pair.warning")}</Text>
        )}
        <Problem text={problem()} />
        {computer === null ? null : (
          <Action
            testID="pair"
            look="primary"
            label={t("pair.pair")}
            busy={busy()}
            onPress={() => void pair()}
          />
        )}
        <Action testID="cancel" label={t("cancel")} onPress={() => props.back()} />
      </View>
    </View>
  );
}
