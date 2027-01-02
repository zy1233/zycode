// The three built-in companions (Pipi, Mochi, Kuro), drawn by hand for the Paper & Ink colors.
//
// Each picture is a list of parts, from back to front. All parts together are the still picture
// (`presetSvgUri`). For a picture that moves, each part is an image of its own, as large as the
// whole picture, and `avatarMotion.ts` moves them one by one.

import type { AvatarMood, AvatarPresetId } from "./avatarModel";

/** What a part is, and so how it moves. All but `backdrop` and `prop` belong to the figure. */
export type PartRole = "backdrop" | "top" | "body" | "eyes" | "face" | "paw" | "prop";

export interface PresetPart {
  role: PartRole;
  /** SVG elements in a 96 x 96 view box. */
  svg: string;
}

/** What the figure wears in a mood. It moves with the head. */
function wornSvg(mood: AvatarMood): string {
  return mood === "working"
    ? '<path d="M22 44 C22 20 74 20 74 44" fill="none" stroke="#2D2A26" stroke-width="4" stroke-linecap="round"/>' +
        '<rect x="16" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>' +
        '<rect x="72" y="40" width="8" height="16" rx="4" fill="#D97757" stroke="#2D2A26" stroke-width="2"/>'
    : "";
}

/** The sign of a mood beside the figure. */
function propSvg(mood: AvatarMood): string {
  switch (mood) {
    case "thinking":
      return (
        '<circle cx="72" cy="24" r="3.5" fill="#7CA5D8"/>' +
        '<circle cx="80" cy="17" r="5" fill="#9BBCE6"/>' +
        '<circle cx="87" cy="11" r="3.2" fill="#BFD5F2"/>'
      );
    case "working":
      return (
        '<rect x="58" y="64" width="28" height="20" rx="4" fill="#232220" stroke="#F4EFE6" stroke-width="2"/>' +
        '<path d="M64 72 L69 75 L64 78 M72 78 L79 78" fill="none" stroke="#7ED6A5" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>'
      );
    case "waiting_approval":
      return (
        '<circle cx="78" cy="20" r="13" fill="#F2B84B" stroke="#2D2A26" stroke-width="2.2"/>' +
        '<line x1="78" y1="13" x2="78" y2="21" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>' +
        '<circle cx="78" cy="26" r="1.8" fill="#2D2A26"/>'
      );
    case "done":
      return (
        '<path d="M79 9 L81.8 16.2 L89 19 L81.8 21.8 L79 29 L76.2 21.8 L69 19 L76.2 16.2 Z" fill="#F2C14E" stroke="#2D2A26" stroke-width="1.5" stroke-linejoin="round"/>' +
        '<circle cx="19" cy="22" r="3" fill="#5CB88A"/>' +
        '<circle cx="24" cy="14" r="2" fill="#D97757"/>'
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

function pipiParts(mood: AvatarMood): PresetPart[] {
  const bg =
    mood === "waiting_approval"
      ? "#FBF1DC"
      : mood === "done"
        ? "#EDF6EE"
        : mood === "error"
          ? "#FCECEB"
          : "#F6EFE6";
  const eyes =
    mood === "done"
      ? '<path d="M34 50 Q39 43 44 50" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/><path d="M52 50 Q57 43 62 50" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>'
      : mood === "error"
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
  const paw =
    mood === "waiting_approval"
      ? '<ellipse cx="22" cy="58" rx="6.5" ry="9" transform="rotate(-22 22 58)" fill="#E07D5A" stroke="#2D2A26" stroke-width="2.2"/>'
      : "";

  return [
    { role: "backdrop", svg: backdropSvg(bg) },
    {
      role: "top",
      svg:
        '<line x1="48" y1="26" x2="48" y2="12" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>' +
        '<circle cx="48" cy="11" r="4.5" fill="#F2B84B" stroke="#2D2A26" stroke-width="2"/>',
    },
    {
      role: "body",
      svg:
        '<circle cx="48" cy="53" r="28" fill="#D97757" stroke="#2D2A26" stroke-width="2.5"/>' +
        '<ellipse cx="48" cy="54" rx="21" ry="18" fill="#FFF9F0"/>' +
        '<ellipse cx="32" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>' +
        '<ellipse cx="64" cy="55" rx="3.8" ry="2.4" fill="#F2A48B" opacity="0.75"/>',
    },
    { role: "eyes", svg: eyes },
    { role: "face", svg: mouth + wornSvg(mood) },
    { role: "paw", svg: paw },
    { role: "prop", svg: propSvg(mood) },
  ];
}

function mochiParts(mood: AvatarMood): PresetPart[] {
  const bg =
    mood === "waiting_approval"
      ? "#FBF2DC"
      : mood === "done"
        ? "#E8F5EC"
        : mood === "error"
          ? "#FCECEB"
          : "#EFF5EE";
  const sprout =
    mood === "error"
      ? '<path d="M48 29 Q47 21 38 22" fill="none" stroke="#4F8A6B" stroke-width="3" stroke-linecap="round"/><ellipse cx="35" cy="23" rx="6" ry="3.4" transform="rotate(-18 35 23)" fill="#7EB08E" stroke="#2D2A26" stroke-width="1.8"/>'
      : '<line x1="48" y1="29" x2="48" y2="17" stroke="#3F785A" stroke-width="3" stroke-linecap="round"/>' +
        '<ellipse cx="40" cy="18" rx="7.5" ry="4.2" transform="rotate(-24 40 18)" fill="#5EA27C" stroke="#2D2A26" stroke-width="1.8"/>' +
        '<ellipse cx="56" cy="18" rx="7.5" ry="4.2" transform="rotate(24 56 18)" fill="#7CC198" stroke="#2D2A26" stroke-width="1.8"/>';
  const eyes =
    mood === "done"
      ? '<path d="M34 52 Q39 46 44 52" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/><path d="M52 52 Q57 46 62 52" fill="none" stroke="#2D2A26" stroke-width="3" stroke-linecap="round"/>'
      : mood === "error"
        ? '<path d="M35 49 Q39 45 43 49 M53 49 Q57 45 61 49" fill="none" stroke="#2D2A26" stroke-width="2.8" stroke-linecap="round"/><circle cx="39" cy="54" r="2.2" fill="#2D2A26"/><circle cx="57" cy="54" r="2.2" fill="#2D2A26"/>'
        : mood === "thinking"
          ? '<circle cx="40" cy="49" r="3.6" fill="#2D2A26"/><circle cx="58" cy="49" r="3.6" fill="#2D2A26"/><circle cx="41" cy="48" r="1.2" fill="#FFF"/><circle cx="59" cy="48" r="1.2" fill="#FFF"/>'
          : '<circle cx="38.5" cy="52" r="3.9" fill="#2D2A26"/><circle cx="57.5" cy="52" r="3.9" fill="#2D2A26"/><circle cx="39.8" cy="50.6" r="1.3" fill="#FFF"/><circle cx="58.8" cy="50.6" r="1.3" fill="#FFF"/>';
  const mouth =
    mood === "error"
      ? '<path d="M44 63 Q48 59 52 63" fill="none" stroke="#2D2A26" stroke-width="2.4" stroke-linecap="round"/>'
      : mood === "thinking"
        ? '<path d="M45 61 L51 61" stroke="#2D2A26" stroke-width="2.4" stroke-linecap="round"/>'
        : '<path d="M43 60 Q48 65 53 60" fill="none" stroke="#2D2A26" stroke-width="2.5" stroke-linecap="round"/>';

  return [
    { role: "backdrop", svg: backdropSvg(bg) },
    { role: "top", svg: sprout },
    {
      role: "body",
      svg:
        '<path d="M21 62 C20 40 31 28 48 28 C65 28 76 40 75 62 C74 75 64 81 48 81 C32 81 22 75 21 62 Z" fill="#FFFDF7" stroke="#2D2A26" stroke-width="2.5"/>' +
        '<path d="M26 70 Q48 77 70 70" fill="none" stroke="#5EA27C" stroke-width="5.5" stroke-linecap="round"/>' +
        '<ellipse cx="31" cy="58" rx="4" ry="2.4" fill="#F4B6B0" opacity="0.8"/>' +
        '<ellipse cx="65" cy="58" rx="4" ry="2.4" fill="#F4B6B0" opacity="0.8"/>',
    },
    { role: "eyes", svg: eyes },
    { role: "face", svg: mouth + wornSvg(mood) },
    { role: "prop", svg: propSvg(mood) },
  ];
}

function kuroParts(mood: AvatarMood): PresetPart[] {
  const bg =
    mood === "waiting_approval"
      ? "#FBF1DC"
      : mood === "done"
        ? "#ECF6EE"
        : mood === "error"
          ? "#FCECEB"
          : "#F2EFEA";
  const eyes =
    mood === "done"
      ? '<path d="M33 52 Q38 46 43 52" fill="none" stroke="#F8E2A8" stroke-width="2.8" stroke-linecap="round"/><path d="M53 52 Q58 46 63 52" fill="none" stroke="#F8E2A8" stroke-width="2.8" stroke-linecap="round"/>'
      : mood === "error"
        ? '<path d="M34 48 L42 56 M42 48 L34 56 M54 48 L62 56 M62 48 L54 56" stroke="#F8E2A8" stroke-width="2.6" stroke-linecap="round"/>'
        : mood === "thinking"
          ? '<circle cx="39" cy="50" r="3.4" fill="#F8E2A8"/><circle cx="59" cy="50" r="3.4" fill="#F8E2A8"/><circle cx="40" cy="49" r="1.2" fill="#2D2A26"/><circle cx="60" cy="49" r="1.2" fill="#2D2A26"/>'
          : '<circle cx="38" cy="52" r="3.8" fill="#F8E2A8"/><circle cx="58" cy="52" r="3.8" fill="#F8E2A8"/><circle cx="39" cy="51" r="1.4" fill="#2D2A26"/><circle cx="59" cy="51" r="1.4" fill="#2D2A26"/>';
  const glasses =
    '<circle cx="38" cy="52" r="8.5" fill="none" stroke="#E5A952" stroke-width="2.3"/>' +
    '<circle cx="58" cy="52" r="8.5" fill="none" stroke="#E5A952" stroke-width="2.3"/>' +
    '<line x1="46.5" y1="52" x2="49.5" y2="52" stroke="#E5A952" stroke-width="2.3"/>';
  const mouth =
    mood === "error"
      ? '<path d="M44 65 Q48 61 52 65" fill="none" stroke="#F4EFE6" stroke-width="2.2" stroke-linecap="round"/>'
      : '<path d="M43 63 Q46 66 48 63 Q50 66 53 63" fill="none" stroke="#F4EFE6" stroke-width="2.2" stroke-linecap="round"/>';

  return [
    { role: "backdrop", svg: backdropSvg(bg) },
    {
      role: "top",
      svg:
        '<polygon points="24,42 29,18 44,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>' +
        '<polygon points="72,42 67,18 52,32" fill="#2E323A" stroke="#1E2026" stroke-width="2.2" stroke-linejoin="round"/>' +
        '<polygon points="28,37 31,24 40,33" fill="#D98B72"/>' +
        '<polygon points="68,37 65,24 56,33" fill="#D98B72"/>',
    },
    {
      role: "body",
      svg:
        '<ellipse cx="48" cy="56" rx="27" ry="24" fill="#2E323A" stroke="#1E2026" stroke-width="2.4"/>' +
        '<polygon points="46,59 50,59 48,61.5" fill="#E69A83"/>' +
        '<line x1="20" y1="56" x2="29" y2="57" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>' +
        '<line x1="20" y1="62" x2="29" y2="61" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>' +
        '<line x1="67" y1="57" x2="76" y2="56" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>' +
        '<line x1="67" y1="61" x2="76" y2="62" stroke="#6E7480" stroke-width="1.8" stroke-linecap="round"/>',
    },
    { role: "eyes", svg: eyes },
    { role: "face", svg: glasses + mouth + wornSvg(mood) },
    { role: "prop", svg: propSvg(mood) },
  ];
}

function backdropSvg(color: string): string {
  return `<rect width="96" height="96" rx="22" fill="${color}"/>`;
}

/** The parts of a companion in a mood, from back to front, without the empty ones. */
export function presetParts(presetId: AvatarPresetId, mood: AvatarMood): PresetPart[] {
  const parts =
    presetId === "mochi"
      ? mochiParts(mood)
      : presetId === "kuro"
        ? kuroParts(mood)
        : pipiParts(mood);
  return parts.filter((part) => part.svg);
}

const uriCache = new Map<string, string>();

/** An SVG of 96 x 96 points that holds `inner`, as a URL for an `<Image>`. */
export function svgUri(inner: string): string {
  let uri = uriCache.get(inner);
  if (!uri) {
    uri = `data:image/svg+xml,${encodeURIComponent(
      `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 96 96">${inner}</svg>`,
    )}`;
    uriCache.set(inner, uri);
  }
  return uri;
}

/** The still picture: all parts in one. */
export function presetSvgUri(presetId: AvatarPresetId, mood: AvatarMood): string {
  return svgUri(
    presetParts(presetId, mood)
      .map((part) => part.svg)
      .join(""),
  );
}
