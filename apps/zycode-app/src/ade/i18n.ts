// App internationalization helpers backed by NSH's built-in `nsh/i18n` (rust-i18n catalogs in
// `apps/zycode-app/locales/en.json` and `locales/zh.json`).

import { locale, localeSettings } from "nsh";
import { availableLocales, setLocale, t } from "nsh/i18n";

export { availableLocales, locale, setLocale, t };

export type LocalePref = "system" | "en" | "zh-CN";

export const LOCALE_STORAGE_KEY = "zycode.locale";

function pickSupportedTag(languages: readonly string[] | undefined, fallback: string): string {
  if (languages) {
    for (const tag of languages) {
      const lower = tag.toLowerCase();
      if (lower.startsWith("zh") || lower.startsWith("en")) return tag;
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
  return value === "system" || value === "en" || value === "zh-CN";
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
  return tag.toLowerCase().startsWith("zh") ? "简体中文" : "English";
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
    "always-approve": () => t("states.mode.always-approve"),
  },
} as const satisfies Record<string, Record<string, () => string>>;

/** The display text of a session status, tool status or permission mode; an unknown value shows as it is. */
export function stateLabel(group: keyof typeof STATE_LABELS, value: string): string {
  const labels: Record<string, () => string> = STATE_LABELS[group];
  return Object.hasOwn(labels, value) ? labels[value]() : value;
}
