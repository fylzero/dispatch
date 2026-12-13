import { Channel, invoke } from "@tauri-apps/api/core";
import type { Settings } from "./types";

export function errorMessage(err: unknown) {
  return String(err).replace(/^Error:\s*/i, "").trim() || "Something went wrong.";
}

export const getSettings = () => invoke<Settings>("get_settings");
export const saveSettings = (settings: Settings) => invoke<Settings>("save_settings", { settings });
export const setWindowBlur = (radius: number) => invoke<void>("set_window_blur", { radius });
export const settingsFilePath = () => invoke<string>("settings_file_path");
export const readTextFile = (path: string) => invoke<string>("read_text_file", { path });
export const writeTextFile = (path: string, contents: string) => invoke<void>("write_text_file", { path, contents });
/** A startup file that can load Dispatch's aliases in other terminals (alias_files.rs). */
export interface StartupFile {
  shell: string;
  path: string;
  writesTo: string | null;
  state: "added" | "yours" | "off";
  line: string;
  error: string | null;
}
export const defaultShellPath = () => invoke<string>("default_shell_path");
export const aliasStartupFiles = () => invoke<StartupFile[]>("alias_startup_files");
export const setAliasesEverywhere = (enabled: boolean) =>
  invoke<StartupFile[]>("set_aliases_everywhere", { enabled });
export const setToggleHotkey = (accelerator: string) => invoke<void>("set_toggle_hotkey", { accelerator });
export const pauseToggleHotkey = (paused: boolean) => invoke<void>("pause_toggle_hotkey", { paused });
/**
 * Closes this window, or only hides it when it is the last one and Dispatch
 * keeps running in the background (then it returns true).
 */
export const closeWindow = () => invoke<boolean>("close_window");

export interface OpenTerminalOptions {
  cols: number;
  rows: number;
  shell?: string;
  cwd?: string;
  onData: (bytes: Uint8Array) => void;
  onExit: () => void;
}

/** Starts a shell; its output arrives as raw bytes on `onData`. */
export function openTerminal(options: OpenTerminalOptions) {
  const onData = new Channel<ArrayBuffer>();
  onData.onmessage = (buffer) => options.onData(new Uint8Array(buffer));
  const onExit = new Channel<null>();
  onExit.onmessage = () => options.onExit();
  return invoke<string>("open_terminal", {
    cols: options.cols,
    rows: options.rows,
    shell: options.shell || null,
    cwd: options.cwd || null,
    onData,
    onExit,
  });
}

export const writeTerminal = (id: string, data: string) => invoke<void>("write_terminal", { id, data });
export const resizeTerminal = (id: string, cols: number, rows: number) =>
  invoke<void>("resize_terminal", { id, cols, rows });
/** The folder a terminal's shell is in now; null when it can't be told. */
export const terminalCwd = (id: string) => invoke<string | null>("terminal_cwd", { id });
/** What to show after the command line `line` as it is typed (see suggest.rs), or null. */
export const suggestCompletion = (id: string, line: string, cwd: string | null, path: string | null) =>
  invoke<string | null>("suggest_completion", { id, line, cwd, path });
export const closeTerminal = (id: string) => invoke<void>("close_terminal", { id });

export interface GitStatusEvent {
  sessions: string[];
  branch: string;
  changes: number | null;
}

/** Tells Dispatch which folder a terminal is in so it can watch its git repo. */
export const watchGitCwd = (id: string, cwd: string) => invoke<void>("watch_git_cwd", { id, cwd });
/** Re-checks the git repo of `id` so sibling panes pick up working-tree changes. */
export const refreshGitRepo = (id: string) => invoke<void>("refresh_git_repo", { id });
