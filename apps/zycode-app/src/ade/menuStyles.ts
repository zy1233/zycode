// Shared Paper & Ink popup menu style tokens used by DesktopChrome, ThemedInput, and ChatWorkspace.

export const MENU_SURFACE_BASE_CLASS =
  "rounded-xl border border-border bg-popover p-1.5 gap-0.5 shadow-lg transition-all duration-150";
export const MENU_POPUP_CLASS = `min-w-56 ${MENU_SURFACE_BASE_CLASS}`;
export const CONTEXT_MENU_POPUP_CLASS = `min-w-48 ${MENU_SURFACE_BASE_CLASS}`;
export const MENU_POPUP_STARTING = "opacity-0 scale-95 -translate-y-1";
export const MENU_POPUP_ENDING = "opacity-0 scale-95";
export const MENU_ROW_CLASS =
  "min-h-7 flex-row items-center justify-between gap-5 rounded-md px-2.5 py-1 hover:bg-accent focus:bg-accent active:opacity-80 disabled:opacity-45";
export const MENU_SEPARATOR_CLASS = "my-1 h-px bg-border";
