// The agent's form question (`ask_user_question`) docked cleanly above the chat composer:
// tactile selectable option cards with radio/checkbox indicators, custom text field, and Send / Skip.
import { signal, Text, View } from "nsh";
import { Button } from "nsh/base";
import { ThemedInput } from "./ThemedInput";
import {
  acceptResult,
  allAnswered,
  type FormAnswer,
  formQuestions,
  toggleOption,
  typeOther,
} from "./formQuestions";
import { t } from "./i18n";
import { AppIcon } from "./icons";
import type { AdeStore } from "./store";
import type { PendingQuestion } from "./types";

export function QuestionCard(props: { store: AdeStore; question: PendingQuestion }) {
  const { store, question } = props;
  const questions = formQuestions(question.params);
  const answers = signal<Record<string, FormAnswer>>({});
  const sending = signal(false);

  const send = async (result: unknown) => {
    if (sending()) return;
    sending.set(true);
    await store.respondQuestion(question.session_id, question.request_id, result);
    sending.set(false);
  };

  return (
    <View
      testID="chat-question-card"
      role="alert"
      accessibilityLiveRegion="assertive"
      class="w-full max-w-3xl self-center rounded-2xl border border-primary/45 bg-card px-4 py-3.5 shadow-md overflow-hidden"
    >
      <View class="w-full gap-3 min-w-0 overflow-hidden">
        <View class="flex-row items-center gap-2">
          <View class="h-5 w-5 items-center justify-center rounded-full bg-primary/15">
            <AppIcon name="sparkles" size={11} class="tint-primary" />
          </View>
          <Text class="text-xs font-semibold text-foreground">{t("chat.question.title")}</Text>
        </View>

        {questions.map((q) => (
          <View class="gap-2 min-w-0">
            <View class="gap-0.5 min-w-0">
              {q.header ? (
                <Text class="text-[11px] font-semibold text-muted-foreground">{q.header}</Text>
              ) : null}
              <Text class="w-full min-w-0 text-sm font-medium text-foreground">{q.question}</Text>
              {q.multiSelect ? (
                <Text class="text-xs text-muted-foreground">{t("chat.question.pickMany")}</Text>
              ) : null}
            </View>
            <View class="flex-row flex-wrap gap-2">
              {q.options.map((option) => {
                const picked = () => (answers()[q.key]?.picked ?? []).includes(option.label);
                return (
                  <Button
                    testID={`chat-question-option-${q.key}-${option.label}`}
                    accessibilityLabel={
                      option.description ? `${option.label}: ${option.description}` : option.label
                    }
                    onPress={() =>
                      answers.update((prev) => ({
                        ...prev,
                        [q.key]: toggleOption(q, prev[q.key], option.label),
                      }))
                    }
                    class={
                      picked()
                        ? "min-h-8 max-w-full flex-row items-start gap-2 rounded-xl border border-primary bg-primary/10 px-3 py-2 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                        : "min-h-8 max-w-full flex-row items-start gap-2 rounded-xl border border-border/70 bg-background/80 px-3 py-2 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
                    }
                  >
                    <View
                      class={
                        picked()
                          ? "mt-0.5 h-3.5 w-3.5 shrink-0 items-center justify-center rounded-full bg-primary"
                          : "mt-0.5 h-3.5 w-3.5 shrink-0 items-center justify-center rounded-full border border-input bg-card"
                      }
                    >
                      {picked() ? (
                        <AppIcon name="check" size={9} class="tint-primary-foreground" />
                      ) : null}
                    </View>
                    <View class="min-w-0 gap-0.5">
                      <Text class="text-xs font-medium text-foreground">{option.label}</Text>
                      {option.description ? (
                        <Text class="text-xs text-muted-foreground line-clamp-2">
                          {option.description}
                        </Text>
                      ) : null}
                    </View>
                  </Button>
                );
              })}
            </View>
            <ThemedInput
              testID={`chat-question-other-${q.key}`}
              accessibilityLabel={t("chat.question.otherA11y", { question: q.question })}
              value={answers()[q.key]?.other ?? ""}
              placeholder={t("chat.question.otherPlaceholder")}
              onChange={({ value }) =>
                answers.update((prev) => ({ ...prev, [q.key]: typeOther(q, prev[q.key], value) }))
              }
              class="min-h-8 rounded-lg border border-input bg-background px-3 py-1.5 text-xs text-foreground focus:border-ring"
            />
          </View>
        ))}

        <View class="flex-row flex-wrap items-center gap-2 pt-0.5">
          <Button
            testID="chat-question-send-btn"
            disabled={sending() || !allAnswered(questions, answers())}
            onPress={() => void send(acceptResult(questions, answers()))}
            class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="check" size={12} class="tint-primary-foreground" />
            <Text class="text-xs font-semibold text-primary-foreground">
              {t("chat.question.send")}
            </Text>
          </Button>
          <Button
            testID="chat-question-skip-btn"
            disabled={sending()}
            onPress={() => void send({ action: "cancel" })}
            class="min-h-8 flex-row items-center justify-center gap-1.5 rounded-lg bg-transparent px-3 py-1.5 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="x" size={12} class="tint-muted-foreground" />
            <Text class="text-xs font-medium text-muted-foreground">{t("chat.question.skip")}</Text>
          </Button>
        </View>
      </View>
    </View>
  );
}
