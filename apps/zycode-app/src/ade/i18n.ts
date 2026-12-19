// App internationalization helpers backed by NSH's built-in `nsh/i18n` (rust-i18n catalogs in
// `apps/zycode-app/locales/en.json` and `locales/zh.json`).

import { locale } from "nsh";
import { availableLocales, setLocale, t } from "nsh/i18n";

export { availableLocales, locale, setLocale, t };

export type LocalePref = "system" | "en" | "zh-CN";

export const LOCALE_STORAGE_KEY = "zycode.locale";

export function isLocalePref(value: string | null | undefined): value is LocalePref {
  return value === "system" || value === "en" || value === "zh-CN";
}

export function applyLocalePref(pref: LocalePref): void {
  try {
    setLocale(pref === "system" ? null : pref);
  } catch {
    // Ignore on restricted test hosts that omit locale mutation.
  }
}

export function resolvedLocaleName(): string {
  try {
    return locale().toLowerCase().startsWith("zh") ? "简体中文" : "English";
  } catch {
    return "English";
  }
}

export function currentLocaleTag(): string {
  try {
    return locale();
  } catch {
    return "en-US";
  }
}
