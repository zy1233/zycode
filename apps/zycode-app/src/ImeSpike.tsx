import { platform, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";

export function ImeSpike() {
  const draft = signal("");
  const composing = signal(false);
  const preedit = signal("");
  const submitted = signal<string[]>([]);
  const blockedDuringComposition = signal(0);
  const escapeCount = signal(0);
  const keyEvents = signal<string[]>([]);

  const handleSubmit = (text: string) => {
    if (composing()) {
      blockedDuringComposition.update((n) => n + 1);
      return;
    }
    const trimmed = text.trim();
    if (!trimmed) return;
    submitted.update((prev) => [...prev, trimmed]);
    draft.set("");
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <View class="rounded-md border border-border bg-card p-3 gap-1">
        <Text class="text-sm font-semibold text-foreground">
          {`CJK IME Gate (platform=${platform.os}, desktop=${platform.desktop})`}
        </Text>
        <Text class="text-xs text-muted-foreground">
          Verify Chinese / Japanese / Korean preedit underline, candidate popup positioning, Enter-to-commit vs Enter-to-submit, and Esc handling.
        </Text>
      </View>

      <Input
        testID="ime-composer"
        multiline
        submitBehavior="submit"
        value={draft()}
        placeholder="输入中文 / 日本語 / 한국어 测试预编辑组合态..."
        onChange={({ value }) => {
          draft.set(value);
        }}
        onCompositionChange={({ composing: isComposing, text }) => {
          composing.set(isComposing);
          preedit.set(text);
        }}
        onKeyPress={({ key }) => {
          keyEvents.update((prev) => [...prev.slice(-11), key]);
          if (key === "Escape" && !composing()) {
            escapeCount.update((n) => n + 1);
            draft.set("");
          }
        }}
        onSubmit={({ text }) => {
          handleSubmit(text);
        }}
        class="h-28 rounded-md border border-border bg-background p-3 text-sm text-foreground placeholder:text-muted-foreground"
      />

      <View class="flex-row gap-2">
        <Button
          testID="ime-send-btn"
          onPress={() => handleSubmit(draft())}
          class="rounded-md bg-primary px-3 py-2"
        >
          <Text class="text-sm text-primary-foreground">Send Draft</Text>
        </Button>
        <Button
          testID="ime-clear-btn"
          onPress={() => {
            draft.set("");
            submitted.set([]);
            keyEvents.set([]);
            escapeCount.set(0);
            blockedDuringComposition.set(0);
          }}
          class="rounded-md border border-border bg-card px-3 py-2"
        >
          <Text class="text-sm text-foreground">Clear Log</Text>
        </Button>
      </View>

      <View class="rounded-md border border-border bg-card p-3 gap-1">
        <Text testID="ime-state" class="text-sm font-semibold text-foreground">
          {`composing=${composing()} preedit=${preedit() || "<none>"} submitted=${submitted().length} blocked=${blockedDuringComposition()} esc=${escapeCount()}`}
        </Text>
        <Text testID="ime-last-submitted" class="text-xs text-foreground">
          {`last_submitted=${submitted().length > 0 ? submitted()[submitted().length - 1] : "<none>"}`}
        </Text>
        <Text testID="ime-keys" class="text-xs text-muted-foreground">
          {`recent_keys=${keyEvents().join(",") || "<none>"}`}
        </Text>
      </View>
    </View>
  );
}
