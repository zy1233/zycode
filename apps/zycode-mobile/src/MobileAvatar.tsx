// Compact stateful companion avatar badge for zycode mobile SessionPage.
// Mirrors the desktop Paper & Ink Pipi companion mood machine without extra APK bloat.

import { Image, View } from "nsh";
import { t } from "nsh/i18n";
import type { Status } from "./types";

export type MobileAvatarMood = "idle" | "thinking" | "working" | "waiting_approval" | "error";

export function deriveMobileMood(status: Status): MobileAvatarMood {
  if (status.approvals.length > 0) return "waiting_approval";
  if (status.error || status.link.state === "offline") return "error";
  if (status.link.state === "connecting") return "thinking";
  if (status.busy) return "working";
  return "idle";
}

function moodOverlay(mood: MobileAvatarMood): string {
  switch (mood) {
    case "thinking":
      return (
        '<circle cx="72" cy="24" r="3.5" fill="#7CA5D8"/>' +
        '<circle cx="80" cy="17" r="5" fill="#9BBCE6"/>' +
        '<circle cx="87" cy="11" r="3.2" fill="#BFD5F2"/>'
      );
    case "working":
      return (
        '<path d="M22 44 C22 20 74 20 74 44" fill="none" stroke="#2D2A26" stroke-width="4" stroke-linecap="round"/>' +
        '<rect x="16" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="72" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="58" y="64" width="28" height="20" rx="4" fill="#232220" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M64 72 L69 75 L64 78 M72 78 L79 78" fill="none" stroke="#7ED6A5" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
      );
    case "waiting_approval":
      return (
        '<circle cx="78" cy="20" r="13" fill="#F2B84B" stroke="#2D2A26" stroke-width="2.2"/>' +
        '<line x1="78" y1="13" x2="78" y2="21" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>' +
        '<circle cx="78" cy="26" r="1.8" fill="#2D2A26"/>'
      );
    case "error":
      return (
        '<path d="M76 16 C76 16 83 25 83 29 A7 7 0 0 1 69 29 C69 25 76 16 76 16 Z" fill="#6BA8E5" stroke="#2D2A26" stroke-width="1.8"/>' +
        '<circle cx="77" cy="74" r="11" fill="#D9534F" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M73 70 L81 78 M81 70 L73 78" stroke="#FFFDF8" stroke-width="2.5" stroke-linecap="round"/>'
      );
    default:
      return '<circle cx="79" cy="18" r="3" fill="#E8A96B" opacity="0.85"/>';
  }
}

const svgCache = new Map<MobileAvatarMood, string>();

export function mobilePipiSvgUri(mood: MobileAvatarMood): string {
  const cached = svgCache.get(mood);
  if (cached) return cached;
  const bg =
    mood === "waiting_approval" ? "#FBF1DC" : mood === "error" ? "#FCECEB" : "#F6EFE6";
  const eyes =
    mood === "error"
      ? '<path d="M35 45 L43 53 M43 45 L35 53 M53 45 L61 53 M61 45 L53 53" stroke="#2D2A26" stroke-width="2.8" stroke-linecap="round"/>'
      : mood === "thinking"
        ? '<circle cx="40" cy="46" r="4" fill="#2D2A26"/><circle cx="58" cy="46" r="4" fill="#2D2A26"/><circle cx="41.5" cy="44.5" r="1.4" fill="#FFF"/><circle cx="59.5" cy="44.5" r="1.4" fill="#FFF"/>'
        : '<circle cx="39" cy="49" r="4.2" fill="#2D2A26"/><circle cx="57" cy="49" r="4.2" fill="#2D2A26"/><circle cx="40.5" cy="47.4" r="1.5" fill="#FFF"/><circle cx="58.5" cy="47.4" r="1.5" fill="#FFF"/>';
  const mouth =
    mood === "error"
      ? '<path d="M43 62 Q48 57 53 62" fill="none" stroke="#2D2A26" stroke-width="2.6" stroke-linecap="round"/>'
      : mood === "thinking"
        ? '<circle cx="50" cy="60" r="2.6" fill="#2D2A26"/>'
        : mood === "waiting_approval"
          ? '<ellipse cx="48" cy="60" rx="3.4" ry="4" fill="#2D2A26"/>'
          : '<path d="M42 58 Q48 64 54 58" fill="none" stroke="#2D2A26" stroke-width="2.6" stroke-linecap="round"/>';
  const svg =
    `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">` +
    `<rect width="96" height="96" rx="22" fill="${bg}"/>` +
    `<line x1="48" y1="22" x2="48" y2="12" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>` +
    `<circle cx="48" cy="11" r="4.5" fill="#F2B84B" stroke="#2D2A26" stroke-width="2"/>` +
    `<circle cx="48" cy="53" r="28" fill="#D97757" stroke="#2D2A26" stroke-width="2.5"/>` +
    `<ellipse cx="48" cy="54" rx="21" ry="18" fill="#FFF9F0"/>` +
    `<ellipse cx="32" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>` +
    `<ellipse cx="64" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>` +
    eyes +
    mouth +
    moodOverlay(mood) +
    `</svg>`;
  const uri = `data:image/svg+xml,${encodeURIComponent(svg)}`;
  svgCache.set(mood, uri);
  return uri;
}

function ringClass(mood: MobileAvatarMood): string {
  switch (mood) {
    case "waiting_approval":
      return "border-warn bg-warn/15";
    case "error":
      return "border-destructive bg-destructive/12";
    case "working":
      return "border-primary bg-primary/10";
    case "thinking":
      return "border-primary/55 bg-accent";
    default:
      return "border-border bg-card";
  }
}

function dotClass(mood: MobileAvatarMood): string {
  switch (mood) {
    case "waiting_approval":
      return "bg-warn";
    case "error":
      return "bg-destructive";
    case "working":
      return "bg-primary";
    case "thinking":
      return "bg-primary/75";
    default:
      return "bg-ok";
  }
}

function moodText(mood: MobileAvatarMood): string {
  switch (mood) {
    case "waiting_approval":
      return t("avatar.mood.waitingApproval");
    case "error":
      return t("avatar.mood.error");
    case "working":
      return t("avatar.mood.working");
    case "thinking":
      return t("avatar.mood.thinking");
    default:
      return t("avatar.mood.idle");
  }
}

export function MobileAvatar(props: { status: Status }) {
  const mood = () => deriveMobileMood(props.status);
  return (
    <View
      testID="session-avatar"
      accessibilityLabel={t("avatar.a11y", { mood: moodText(mood()) })}
      style={{ width: 36, height: 36 }}
      class={`relative shrink-0 items-center justify-center overflow-hidden rounded-xl border p-0.5 ${ringClass(mood())}`}
    >
      <Image
        src={mobilePipiSvgUri(mood())}
        style={{ width: 32, height: 32 }}
        class="pointer-events-none rounded-[9px] object-cover"
      />
      <View
        class={`absolute bottom-0.5 right-0.5 h-2.5 w-2.5 rounded-full border border-background ${dotClass(mood())}`}
      />
    </View>
  );
}
