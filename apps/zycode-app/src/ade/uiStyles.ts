// Shared Paper & Ink interaction & surface tokens for a calm, low-chrome agent desktop UI
// modeled on Codex and Claude Code (borderless ghost controls, floating popovers, tactile pills).

export const GHOST_ICON_BTN =
  "min-h-7 min-w-7 items-center justify-center rounded-lg bg-transparent px-1.5 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const GHOST_ICON_BTN_ACTIVE =
  "min-h-7 min-w-7 items-center justify-center rounded-lg bg-secondary px-1.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const GHOST_ICON_BTN_SM =
  "min-h-6 min-w-6 items-center justify-center rounded-md bg-transparent px-1 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const GHOST_ICON_BTN_TITLEBAR =
  "min-h-6 min-w-6 items-center justify-center rounded-md bg-transparent px-1.5 py-0.5 hover:bg-sidebar-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const COMPOSER_PILL_BTN =
  "min-h-7 flex-row items-center gap-1.5 rounded-full bg-transparent px-2.5 py-1 hover:bg-accent/80 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const COMPOSER_PILL_BTN_ACTIVE =
  "min-h-7 flex-row items-center gap-1.5 rounded-full bg-secondary px-2.5 py-1 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const COMPOSER_PILL_PLAN =
  "min-h-7 flex-row items-center gap-1.5 rounded-full border border-primary/40 bg-primary/10 px-2.5 py-1 hover:bg-primary/15 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const COMPOSER_PILL_WARN =
  "min-h-7 flex-row items-center gap-1.5 rounded-full border border-destructive/40 bg-destructive/10 px-2.5 py-1 hover:bg-destructive/15 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const PICKER_POPUP_CLASS =
  "min-w-64 max-w-80 rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg transition-all duration-150";

export const PICKER_OPTION_CLASS =
  "w-full min-w-0 flex-row items-center justify-between gap-2.5 rounded-lg px-2.5 py-2 hover:bg-accent active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const PICKER_OPTION_ACTIVE_CLASS =
  "w-full min-w-0 flex-row items-center justify-between gap-2.5 rounded-lg bg-accent px-2.5 py-2 active:opacity-80 focus-visible:ring-2 focus-visible:ring-ring";

export const SEGMENT_GROUP_CLASS = "flex-row items-center gap-0.5 rounded-lg bg-muted/80 p-0.5";

export const SEGMENT_ITEM_ACTIVE =
  "min-h-6 flex-row items-center justify-center gap-1 rounded-md bg-card px-2.5 py-1 shadow-sm focus-visible:ring-2 focus-visible:ring-ring";

export const SEGMENT_ITEM_IDLE =
  "min-h-6 flex-row items-center justify-center gap-1 rounded-md bg-transparent px-2.5 py-1 hover:bg-card/60 focus-visible:ring-2 focus-visible:ring-ring";

export const KBD_PILL_CLASS =
  "shrink-0 rounded border border-border/70 bg-muted/70 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground";
