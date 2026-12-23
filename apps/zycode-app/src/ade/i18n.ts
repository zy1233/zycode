// App internationalization helpers backed by NSH's built-in `nsh/i18n` (rust-i18n catalogs in
// `apps/zycode-app/locales/{en,zh,ja,ko,fr,es}.json`).

import { locale, localeSettings } from "nsh";
import { availableLocales, setLocale, t } from "nsh/i18n";

export { availableLocales, locale, setLocale, t };

export type LocalePref = "system" | "en" | "zh-CN" | "ja" | "ko" | "fr" | "es";

export const LOCALE_STORAGE_KEY = "zycode.locale";

const SUPPORTED_PREFIXES = ["zh", "ja", "ko", "fr", "es", "en"] as const;

function pickSupportedTag(languages: readonly string[] | undefined, fallback: string): string {
  if (languages) {
    for (const tag of languages) {
      const lower = tag.toLowerCase();
      if (SUPPORTED_PREFIXES.some((prefix) => lower.startsWith(prefix))) {
        return tag;
      }
    }
  }
  return fallback;
}

function readRuntimeLocaleTag(): string {
  try {
    const fallback = locale();
    try {
      return pickSupportedTag(localeSettings().languages, fallback);
    } catch {
      return fallback;
    }
  } catch {
    return "en-US";
  }
}

let localeOverrideActive = false;
let cachedSystemLocaleTag: string | null = null;

export function isLocalePref(value: string | null | undefined): value is LocalePref {
  return (
    value === "system" ||
    value === "en" ||
    value === "zh-CN" ||
    value === "ja" ||
    value === "ko" ||
    value === "fr" ||
    value === "es"
  );
}

export function applyLocalePref(pref: LocalePref): void {
  if (pref === "system") {
    try {
      setLocale(null);
    } catch {
      // Ignore on restricted test hosts that omit locale mutation.
    }
    localeOverrideActive = false;
    cachedSystemLocaleTag = readRuntimeLocaleTag();
    return;
  }
  if (!localeOverrideActive) {
    cachedSystemLocaleTag = readRuntimeLocaleTag();
  }
  localeOverrideActive = true;
  try {
    setLocale(pref);
  } catch {
    // Ignore on restricted test hosts that omit locale mutation.
  }
}

export function resolvedLocaleName(): string {
  const tag = localeOverrideActive
    ? (cachedSystemLocaleTag ?? readRuntimeLocaleTag())
    : readRuntimeLocaleTag();
  if (!localeOverrideActive) {
    cachedSystemLocaleTag = tag;
  }
  const lower = tag.toLowerCase();
  if (lower.startsWith("zh")) return "简体中文";
  if (lower.startsWith("ja")) return "日本語";
  if (lower.startsWith("ko")) return "한국어";
  if (lower.startsWith("fr")) return "Français";
  if (lower.startsWith("es")) return "Español";
  return "English";
}

export function currentLocaleTag(): string {
  try {
    return locale();
  } catch {
    return "en-US";
  }
}

const STATE_LABELS = {
  session: {
    idle: () => t("states.session.idle"),
    busy: () => t("states.session.busy"),
    aborting: () => t("states.session.aborting"),
  },
  tool: {
    pending: () => t("states.tool.pending"),
    in_progress: () => t("states.tool.in_progress"),
    running: () => t("states.tool.running"),
    completed: () => t("states.tool.completed"),
    failed: () => t("states.tool.failed"),
  },
  mode: {
    ask: () => t("states.mode.ask"),
    auto: () => t("states.mode.auto"),
    plan: () => t("states.mode.plan"),
    "always-approve": () => t("states.mode.always-approve"),
  },
} as const satisfies Record<string, Record<string, () => string>>;

/** The display text of a session status, tool status or permission mode; an unknown value shows as it is. */
export function stateLabel(group: keyof typeof STATE_LABELS, value: string): string {
  const labels: Record<string, () => string> = STATE_LABELS[group];
  return Object.hasOwn(labels, value) ? labels[value]() : value;
}
