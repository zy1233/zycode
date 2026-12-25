// The two text scales of the Markdown views (`ThemedTextView`).
//
// NSH's TextView gives each part a fixed size, made for one reading size: text 15/25.5, H1 27,
// H2 20, H3 17, tables 14, code 13. A size on the view itself (`class="text-xs"`) changes the
// paragraphs only, so a card with 12px text had 27px headings and 14px tables. A scale therefore
// names every part that has a size of its own, and it is the only place that sets one.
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
    root: "text-[15px] leading-6",
    paragraph: "max-w-[640px]",
    heading: "max-w-[640px]",
  },
  compact: {
    root: "text-xs gap-2",
    heading: "tracking-normal mt-1 first:mt-0",
    heading1: "text-sm",
    heading2: "text-[13px] leading-[18px]",
    heading3: "text-xs",
    heading4: "text-xs",
    heading5: "text-xs",
    heading6: "text-xs",
    // The box of a task and the icon of an alert are placed for lines of 25.5px.
    taskMarker: "size-3.5 mt-px",
    alertIcon: "mt-0",
    code: "text-xs",
    keyboard: "text-xs",
    small: "text-[11px]",
    codeBlock: "text-xs leading-[18px]",
    table: "text-xs leading-[18px]",
    tableHeaderCell: "text-xs leading-[18px]",
    footnotes: "text-xs",
  },
};
