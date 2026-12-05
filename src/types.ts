export type ThemePreference = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";
export type CursorStyle = "block" | "bar" | "underline";
export type PaneLabelStyle = "notch" | "bar" | "clear";
export type PaneLabelAlign = "left" | "center" | "right";
export type SuggestionAcceptKey = "right" | "tab" | "both";
export type { ToastPosition } from "./toastPosition";
import type { ToastPosition } from "./toastPosition";

/** Mirrors `Settings` in src-tauri/src/settings.rs. */
export interface Settings {
  theme: ThemePreference;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  cursorStyle: CursorStyle;
  cursorBlink: boolean;
  /** Blank means the login shell from $SHELL. */
  shell: string;
  /** Folder new tabs start in; `~` is home. Blank or missing folders fall back to home. */
  startDirectory: string;
  scrollback: number;
  /** Terminal background opacity, 0.3–1. */
  opacity: number;
  /** Blur radius behind the see-through background; 0 is off. */
  blur: number;
  /** How much unfocused panes in a split tab are dimmed, 0 (off) to 0.8. */
  paneDim: number;
  /** How a named pane shows its name: a notch hanging from its top edge, a full-width bar, or plain text. */
  paneLabelStyle: PaneLabelStyle;
  /** Where along the pane's top edge its name sits. */
  paneLabelAlign: PaneLabelAlign;
  /** Where toasts show in the window: one of nine spots. */
  toastPosition: ToastPosition;
  /** zsh and bash show Dispatch's prompt: Node version, folder, git branch, changed files. New tabs only. */
  dispatchPrompt: boolean;
  /** With the Dispatch prompt, commands are typed on the line below its chips instead of after them. New tabs only. */
  typeBelowPrompt: boolean;
  /** As you type, the file, folder, or command Tab would most likely complete shows in grey after the cursor. */
  suggestions: boolean;
  /** What fills in a suggestion: Tab, Right arrow (and End, Command+Right), or both (the default). */
  suggestionAcceptKey: SuggestionAcceptKey;
  /** Short names for commands in named groups, defined in every new tab after the shell's own startup files. */
  aliasGroups: AliasGroup[];
  /** Close and Command+Q hide Dispatch; its tabs keep running. */
  keepRunningInBackground: boolean;
  /** Global shortcut that shows or hides Dispatch, like "Cmd+Backquote". Empty is off. */
  toggleHotkey: string;
  /** Look for a new release at launch and every few hours, and say when one is ready. */
  autoCheckUpdates: boolean;
  /** Layouts saved from the ⋮ menu in the tab bar, at most MAX_LAYOUTS. */
  layouts: SavedLayout[];
  /** The saved layout the first window opens with when Dispatch starts; blank opens one plain tab. */
  defaultLayout: string;
}

/** An alias from Settings › Terminal: typing `name` runs `command`, with anything typed after it added on. */
export interface Alias {
  name: string;
  command: string;
}

/** Aliases kept together under a name in Settings; the shells see one list, group after group. */
export interface AliasGroup {
  name: string;
  aliases: Alias[];
}

/** One pane in a saved layout: its share of its split, its name and color, and the folder its shell was in. */
export interface LayoutTemplatePane {
  kind: "pane";
  weight: number;
  name?: string;
  color?: string;
  /** The folder the pane opens in; `~` is home. A missing folder falls back to the Starting directory. */
  cwd?: string;
}

/** A split in a saved layout: "x" side by side, "y" stacked. */
export interface LayoutTemplateSplit {
  kind: "split";
  axis: "x" | "y";
  weight: number;
  children: LayoutTemplateNode[];
}

export type LayoutTemplateNode = LayoutTemplatePane | LayoutTemplateSplit;

/** The tab group a saved tab was in. Neighbouring tabs with the same group make one group again. */
export interface LayoutTemplateGroup {
  name: string;
  color?: string;
  collapsed?: boolean;
}

/** One tab in a saved layout. */
export interface LayoutTemplateTab {
  name?: string;
  color?: string;
  group?: LayoutTemplateGroup;
  root: LayoutTemplateNode;
}

/** A named set of tabs, with their panes, names, colors and sizes. */
export interface SavedLayout {
  name: string;
  tabs: LayoutTemplateTab[];
}

