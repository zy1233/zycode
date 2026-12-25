// The two text scales of the Markdown views (`ThemedTextView`).
//
// NSH's TextView gives each part a fixed size and line, made for one reading size: text 15/25.5,
// H1 27/34, H2 20/27, H3 17/23, tables 14/22, code 13/21. `class="text-xs"` on the view changes the
// size of its paragraphs only, so a card had 12px text in 25.5px lines under 27px headings. A scale
// therefore names every part that has a size of its own, and it is the only place that sets one.
//
// Each size has its line (`text-xs/[18px]`). The line of a Tailwind step is only a default: `text-xs`
// alone keeps the line that NSH gave the part.
import type { TextViewProps } from "nsh/base";

/**
 * `reading`: long text that the user reads (replies, plans). `compact`: Markdown in a card of the
 * 12px interface (notices, `/btw`, swarm, tool details).
 */
export type TextViewTypography = "reading" | "compact";

type PartClasses = NonNullable<TextViewProps["classes"]>;

export const TEXT_VIEW_CLASSES: Record<TextViewTypography, PartClasses> = {
  // 640px is about 67 Latin or 42 Chinese characters. The limit is on the paragraphs and headings
  // (also those in lists, quotes and alerts), not on the view: code and tables use the whole width.
  reading: {
    root: "text-[15px]/6",
    paragraph: "max-w-[640px]",
    heading: "max-w-[640px]",
  },
  compact: {
    root: "text-xs/[18px] gap-2",
    heading: "tracking-normal mt-1 first:mt-0",
    heading1: "text-sm/5",
    heading2: "text-[13px]/[18px]",
    heading3: "text-xs/[18px]",
    heading4: "text-xs/[18px]",
    heading5: "text-xs/[18px]",
    heading6: "text-xs/[18px]",
    // The box of a task and the icon of an alert are placed for lines of 25.5px.
    taskMarker: "size-3.5 mt-0.5",
    alertIcon: "mt-px",
    code: "text-xs/[18px]",
    keyboard: "text-xs/[18px]",
    small: "text-[11px]/[18px]",
    codeBlock: "text-xs/[18px]",
    table: "text-xs/[18px]",
    tableHeaderCell: "text-xs/[18px]",
    footnotes: "text-xs/[18px]",
  },
};
