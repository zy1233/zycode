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
