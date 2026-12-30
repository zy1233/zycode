// A question of the agent. The owner of the phone confirms each answer on the screen lock.
import { Keyboard, Scroll, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { codeOf, reason } from "./backend";
import { Action, Problem } from "./parts";
import type { Approval } from "./types";

export function ApprovalCard(props: {
  approval: Approval;
  /** Other questions that wait. */
  more: number;
  answer: (option: string, title: string) => Promise<boolean>;
}) {
  const asked = signal<string | null>(null);
  const problem = signal<string | null>(null);

  const answer = async (option: string, name: string) => {
    // What comes next needs the room: the screen lock, or the reason why there is no answer.
    Keyboard.dismiss();
    problem.set(null);
    asked.set(option);
    try {
      const title = `${name}: ${props.approval.tool}`;
      if (!(await props.answer(option, title))) problem.set(t("approval.before"));
    } catch (error) {
      const code = codeOf(error);
      if (code === "cancelled") problem.set(t("approval.cancelled"));
      else if (code === "no-screen-lock") problem.set(t("approval.noScreenLock"));
      else if (code === "gone") problem.set(t("approval.gone"));
      else problem.set(reason(error));
    } finally {
      asked.set(null);
    }
  };

  return (
    <View
      testID="approval"
      class="min-h-0 shrink gap-2 rounded-xl border border-primary bg-card p-3"
    >
      <Text class="text-base font-semibold text-foreground">
        {t("approval.title", { tool: props.approval.tool })}
      </Text>
      {/* With the keyboard there is little room: this part gets smaller, and the buttons stay. */}
      <Scroll
        testID="approval-detail"
        class="max-h-48 min-h-8 shrink rounded-lg border border-border bg-background"
        contentClass="gap-1 p-2"
      >
        {props.approval.detail === props.approval.summary ? null : (
          <Text class="select-text text-sm text-foreground">{props.approval.summary}</Text>
        )}
        <Text class="select-text font-mono text-xs text-foreground">{props.approval.detail}</Text>
      </Scroll>
      {props.approval.options.length === 0 ? (
        <Text class="text-sm text-muted-foreground">{t("approval.onComputer")}</Text>
      ) : null}
      <Problem text={problem()} />
      <View class="shrink-0 flex-row flex-wrap gap-2">
        {props.approval.options.map((option) => (
          <Action
            testID={`answer-${option.id}`}
            look={option.kind.startsWith("allow") ? "primary" : "danger"}
            label={option.name}
            busy={asked() === option.id}
            disabled={asked() !== null}
            onPress={() => void answer(option.id, option.name)}
          />
        ))}
      </View>
      {props.more > 0 ? (
        <Text class="text-xs text-muted-foreground">{t("approval.more", { count: props.more })}</Text>
      ) : null}
    </View>
  );
}
