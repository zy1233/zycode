// The agent's form question (`ask_user_question`) in the chat: one row of option buttons for
// each question, a field for the user's own answer, and Send / Skip. Skip sends `cancel`, and
// the agent goes on without an answer.
import { signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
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
      class="border-b border-primary/40 bg-card px-5 py-2.5 overflow-hidden"
    >
      <View class="w-full max-w-3xl self-center gap-3 min-w-0 overflow-hidden">
        <Text class="text-xs font-semibold text-foreground">{t("chat.question.title")}</Text>
        {questions.map((q) => (
          <View class="gap-1.5 min-w-0">
            {q.header ? (
              <Text class="text-xs font-medium text-muted-foreground">{q.header}</Text>
            ) : null}
            <Text class="w-full min-w-0 text-sm text-foreground">{q.question}</Text>
            {q.multiSelect ? (
              <Text class="text-xs text-muted-foreground">{t("chat.question.pickMany")}</Text>
            ) : null}
            <View class="flex-row flex-wrap gap-2">
              {q.options.map((option) => {
                const picked = () => (answers()[q.key]?.picked ?? []).includes(option.label);
                return (
                  <Button
                    testID={`chat-question-option-${q.key}-${option.label}`}
                    accessibilityLabel={option.description ? `${option.label}: ${option.description}` : option.label}
                    onPress={() =>
                      answers.update((prev) => ({
                        ...prev,
                        [q.key]: toggleOption(q, prev[q.key], option.label),
                      }))
                    }
                    class={`min-h-7 max-w-full flex-col items-start justify-center rounded-md border px-3 py-1 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring ${
                      picked() ? "border-primary bg-primary/10" : "border-border bg-background hover:bg-accent"
                    }`}
                  >
                    <Text class="text-xs font-medium text-foreground">
                      {picked() ? `✓ ${option.label}` : option.label}
                    </Text>
                    {option.description ? (
                      <Text class="text-xs text-muted-foreground line-clamp-2">{option.description}</Text>
                    ) : null}
                  </Button>
                );
              })}
            </View>
            <Input
              autoCapitalize="none"
              autoCorrect={false}
              testID={`chat-question-other-${q.key}`}
              accessibilityLabel={t("chat.question.otherA11y", { question: q.question })}
              value={answers()[q.key]?.other ?? ""}
              placeholder={t("chat.question.otherPlaceholder")}
              onChange={({ value }) =>
                answers.update((prev) => ({ ...prev, [q.key]: typeOther(q, prev[q.key], value) }))
              }
              class="min-h-7 rounded-md border border-border bg-background px-2 py-1 text-xs text-foreground"
            />
          </View>
        ))}
        <View class="flex-row flex-wrap gap-2">
          <Button
            testID="chat-question-send-btn"
            disabled={sending() || !allAnswered(questions, answers())}
            onPress={() => void send(acceptResult(questions, answers()))}
            class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md bg-primary px-3 py-1 hover:opacity-90 active:opacity-80 disabled:opacity-50 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="check" size={12} class="tint-primary-foreground" />
            <Text class="text-xs font-medium text-primary-foreground">{t("chat.question.send")}</Text>
          </Button>
          <Button
            testID="chat-question-skip-btn"
            disabled={sending()}
            onPress={() => void send({ action: "cancel" })}
            class="min-h-7 flex-row items-center justify-center gap-1.5 rounded-md border border-border bg-background px-3 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring"
          >
            <AppIcon name="x" size={12} class="tint-foreground" />
            <Text class="text-xs font-medium text-foreground">{t("chat.question.skip")}</Text>
          </Button>
        </View>
      </View>
    </View>
  );
}
