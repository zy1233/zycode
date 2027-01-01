// The small parts that the pages share. A target for a finger is 48 points high.
import { type JSX, Text, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "nsh/i18n";

export function Header(props: {
  title: string;
  subtitle?: string;
  back?: () => void;
  leading?: JSX.Element;
  children?: JSX.Element;
}) {
  return (
    <View class="min-h-14 flex-row items-center gap-2 border-b border-border px-3 py-1">
      {props.back ? (
        <Button
          testID="back"
          accessibilityLabel={t("back")}
          onPress={() => props.back?.()}
          class="h-12 w-10 items-center justify-center rounded-lg active:bg-accent"
        >
          <Text class="text-2xl text-foreground">‹</Text>
        </Button>
      ) : null}
      {props.leading ?? null}
      <View class="flex-1 min-w-0 px-1">
        <Text class="line-clamp-1 text-lg font-semibold text-foreground">{props.title}</Text>
        {props.subtitle ? (
          <Text testID="subtitle" class="line-clamp-2 text-xs text-muted-foreground">
            {props.subtitle}
          </Text>
        ) : null}
      </View>
      {props.children}
    </View>
  );
}

const LOOKS = {
  primary: ["bg-primary", "text-primary-foreground"],
  plain: ["border border-border bg-card", "text-foreground"],
  danger: ["border border-destructive bg-card", "text-destructive"],
} as const;

export function Action(props: {
  testID: string;
  label: string;
  look?: keyof typeof LOOKS;
  disabled?: boolean;
  busy?: boolean;
  onPress: () => void;
}) {
  const look = () => LOOKS[props.look ?? "plain"];
  return (
    <Button
      testID={props.testID}
      disabled={props.disabled || props.busy}
      busy={props.busy}
      onPress={() => props.onPress()}
      class={`min-h-12 items-center justify-center rounded-lg px-4 py-2 active:opacity-70 disabled:opacity-50 ${look()[0]}`}
    >
      <Text class={`text-base font-medium text-center ${look()[1]}`}>
        {props.busy ? `${props.label}…` : props.label}
      </Text>
    </Button>
  );
}

/** What went wrong, or nothing. */
export function Problem(props: { text: string | null }) {
  return (
    <View>
      {props.text ? (
        <Text testID="problem" class="select-text text-sm text-destructive">
          {props.text}
        </Text>
      ) : null}
    </View>
  );
}
