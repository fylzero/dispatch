import { computed, nextTick, ref, toRaw } from "vue";
import { homeDir } from "@tauri-apps/api/path";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  type Axis,
  type Direction,
  type LayoutNode,
  countPanes,
  firstPane,
  layout,
  neighborOf,
  removePane,
  siblingsAfterSplit,
  splitPane,
  swapPanes,
} from "./splits";
import * as api from "./api";
import { LABEL_COLORS } from "./colors";
import { isWindows } from "./platform";
import { settings } from "./settings";
import { showToast } from "./toast";
import type { LayoutTemplateNode, LayoutTemplateTab, SavedLayout } from "./types";

export const SETTINGS_TAB_ID = "settings";
export const CHANGELOG_TAB_ID = "changelog";

export const SETTINGS_SECTIONS = ["general", "appearance", "terminal", "aliases", "hotkeys", "json"] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

/** Panes one split can hold side by side (⌘D). */
export const MAX_SIDE_BY_SIDE = 8;
/** Panes one split can hold stacked (⌘⇧D). */
export const MAX_STACKED = 12;
/** Smallest a pane may become, in pixels, from splitting or dragging. */
export const MIN_PANE_WIDTH = 80;
export const MIN_PANE_HEIGHT = 48;

/**
 * True while a split divider is being dragged. Terminals keep their rows and
 * columns until it is let go, so the shells don't redraw on every pixel.
 */
export const dividerDragging = ref(false);

export interface AppTab {
  id: string;
  title: string;
  kind: "terminal";
  /** A color id from LABEL_COLORS, set from the tab's right-click menu. */
  color?: string;
  /** True when the title is a name someone typed (the tab's or its pane's), not the shell's title. */
  named?: boolean;
  /** The id of the tab group it's in, if any. */
  group?: string;
}

/**
 * A tab group: neighbouring terminal tabs folded under one named chip in the
 * tab bar, which shows or hides them. A group's tabs always sit together.
 */
export interface TabGroup {
  id: string;
  /** May be blank: the chip then shows only its color. */
  name: string;
  /** A color id from LABEL_COLORS. */
  color: string;
  collapsed: boolean;
}

/** A terminal tab: a tree of split panes and the one that has focus. */
export interface TerminalTab {
  id: string;
  root: LayoutNode;
  activePane: string;
  /** A name given by renaming the tab; without one it follows the focused pane. */
  name?: string;
  /** A color id from LABEL_COLORS. */
  color?: string;
  /** The id of the TabGroup it's in, if any. */
  group?: string;
}

/** What the menu can ask of a terminal pane. */
export interface TerminalHandle {
  focus(): void;
  clear(): void;
  selectAll(): void;
  /** The text selected in the pane, or "" when nothing is. */
  selection(): string;
  /** Types text into the shell as if from the keyboard (not a bracketed paste, which zsh highlights). */
  type(text: string): void;
  /** The folder the pane's shell is in now, when it can be told. */
  cwd(): Promise<string | null>;
}

const terminals = ref<TerminalTab[]>([]);
const paneTitles = ref<Record<string, string>>({});
/** Names given to panes from their right-click menu; shown on the pane and used as its title. */
const paneNames = ref<Record<string, string>>({});
/** Color ids given to panes from their right-click menu. */
const paneColors = ref<Record<string, string>>({});
export const tabGroups = ref<TabGroup[]>([]);
/** The tab or pane whose name is being edited in place. */
export const renamingTab = ref<string | null>(null);
export const renamingPane = ref<string | null>(null);
export const settingsSection = ref<SettingsSection>("general");
export const activeId = ref("");
/** The terminal tab to return to when leaving Settings or Change Log. */
let lastTerminalId = "";

const handles = new Map<string, TerminalHandle>();
/** Where a pane made by a split should start: the folder of the pane it split from. */
const startDirs = new Map<string, Promise<string | null>>();

/** The folder a new pane should start in, once; undefined for the default (a new tab). */
export function takeStartDir(paneId: string) {
  const dir = startDirs.get(paneId);
  startDirs.delete(paneId);
  return dir;
}
let nextTab = 1;
let nextId = 1;
const newId = (prefix: string) => `${prefix}-${nextId++}`;

function titleOf(paneId: string) {
  return paneNames.value[paneId] || paneTitles.value[paneId] || "Terminal";
}

export const tabs = computed<AppTab[]>(() =>
  terminals.value.map((tab) => ({
    id: tab.id,
    title: tab.name || titleOf(tab.activePane),
    kind: "terminal" as const,
    color: tab.color,
    named: Boolean(tab.name || paneNames.value[tab.activePane]),
    group: tab.group,
  })),
);

/** Terminal tabs in the order they opened, so reordering tabs never moves their DOM. */
export const terminalTabs = computed(() =>
  [...terminals.value].sort((a, b) => a.id.localeCompare(b.id, undefined, { numeric: true })),
);

export function registerTerminal(paneId: string, handle: TerminalHandle) {
  handles.set(paneId, handle);
  return () => handles.delete(paneId);
}

/** The pane a file drag is over, for its outline. */
export const dropTargetPane = ref<string | null>(null);

/** The visible pane under a point in the window, if any. */
function paneAt(x: number, y: number) {
  const element = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-pane-id]");
  const id = element?.dataset.paneId;
  return id && handles.has(id) ? id : null;
}

/**
 * Backslash-escapes a path so a shell reads it as one word, like Terminal.app.
 * Windows shells get double quotes instead, and a path with a newline gets single quotes.
 */
export function shellEscapePath(path: string) {
  if (isWindows) return /[\s&()^%!;,'"]/.test(path) ? `"${path}"` : path;
  if (/[\n\r]/.test(path)) return `'${path.replace(/'/g, `'\\''`)}'`;
  return path.replace(/[\s!"#$&'()*;<>?[\\\]^`{|}~]/g, "\\$&");
}

export function dragOver(x: number, y: number) {
  dropTargetPane.value = activeTab() ? (paneAt(x, y) ?? null) : null;
}

/** Types dropped files' paths into the pane under the cursor (or the focused one) and focuses it. */
export function dropPaths(paths: string[], x: number, y: number) {
  dropTargetPane.value = null;
  const tab = activeTab();
  if (!tab || !paths.length) return;
  const id = paneAt(x, y) ?? tab.activePane;
  const handle = handles.get(id);
  if (!handle) return;
  tab.activePane = id;
  handle.type(paths.map(shellEscapePath).join(" "));
  handle.focus();
}

function activeTab() {
  return terminals.value.find((tab) => tab.id === activeId.value);
}

/** The focused pane of the tab that is showing, if it is a terminal tab. */
export function activeTerminal() {
  const tab = activeTab();
  return tab ? handles.get(tab.activePane) : undefined;
}

export function activate(id: string) {
  /* A tab picked while its group is collapsed (a shortcut, the menu) opens the group. */
  const tab = terminals.value.find((item) => item.id === id);
  const group = groupOf(tab?.group);
  if (group?.collapsed) group.collapsed = false;
  activeId.value = id;
  if (tab) {
    lastTerminalId = tab.id;
    void nextTick(() => handles.get(tab.activePane)?.focus());
  }
}

export function focusPane(tabId: string, paneId: string) {
  const tab = terminals.value.find((item) => item.id === tabId);
  if (!tab || tab.activePane === paneId) return;
  tab.activePane = paneId;
}

/** The saved layout this window last opened or saved, shown with a check in the layouts menu. */
export const currentLayout = ref<string | null>(null);

/** The saved layout Dispatch opens with at launch, if one is set and still saved. */
export function defaultLayout(): SavedLayout | undefined {
  const { layouts, defaultLayout: name } = settings.value;
  return name ? layouts?.find((saved) => saved.name === name && saved.tabs?.length) : undefined;
}

const isColor = (value: unknown): value is string =>
  typeof value === "string" && LABEL_COLORS.some((color) => color.id === value);
const isName = (value: unknown): value is string => typeof value === "string" && value.trim() !== "";
const weightOf = (value: unknown) => (typeof value === "number" && value > 0 && Number.isFinite(value) ? value : 1);

/** A layout tree from a template, with fresh ids, naming and coloring its panes. Bad entries become plain panes. */
function buildNode(template: LayoutTemplateNode | undefined): LayoutNode {
  const weight = weightOf(template?.weight);
  if (template?.kind === "split" && Array.isArray(template.children) && template.children.length) {
    const children = template.children.map(buildNode);
    if (children.length === 1) return { ...children[0], weight };
    return { kind: "split", id: newId("split"), axis: template.axis === "y" ? "y" : "x", weight, children };
  }
  const id = newId("pane");
  const name = template?.kind === "pane" ? template.name : undefined;
  const color = template?.kind === "pane" ? template.color : undefined;
  const cwd = template?.kind === "pane" ? template.cwd : undefined;
  if (isName(cwd)) startDirs.set(id, Promise.resolve(cwd.trim()));
  if (isName(name)) paneNames.value = { ...paneNames.value, [id]: name.trim() };
  if (isColor(color)) paneColors.value = { ...paneColors.value, [id]: color };
  return { kind: "pane", id, weight };
}

/**
 * Rebuilds the groups of a layout's tabs: each run of neighbouring tabs saved
 * with the same group becomes one new group.
 */
function buildGroups(templates: LayoutTemplateTab[], opened: TerminalTab[]) {
  const made: TabGroup[] = [];
  let previous: { key: string; id: string } | null = null;
  templates.forEach((template, index) => {
    const saved = template.group;
    if (!saved || typeof saved !== "object" || typeof saved.name !== "string") {
      previous = null;
      return;
    }
    const color = isColor(saved.color) ? saved.color : undefined;
    const key = `${saved.name.trim()}\u0000${color ?? ""}`;
    if (previous?.key !== key) {
      const group: TabGroup = {
        id: newId("group"),
        name: saved.name.trim(),
        color: color ?? LABEL_COLORS[(tabGroups.value.length + made.length) % LABEL_COLORS.length].id,
        collapsed: saved.collapsed === true,
      };
      made.push(group);
      previous = { key, id: group.id };
    }
    opened[index].group = previous.id;
  });
  return made;
}

function buildTab(template?: LayoutTemplateTab): TerminalTab {
  const root: LayoutNode = template ? buildNode(template.root) : { kind: "pane", id: newId("pane"), weight: 1 };
  root.weight = 1;
  const name = template?.name;
  const color = template?.color;
  return {
    id: `term-${nextTab++}`,
    root,
    activePane: firstPane(root),
    name: isName(name) ? name.trim() : undefined,
    color: isColor(color) ? color : undefined,
  };
}

/** A new terminal tab: one pane, or the panes of a layout's tab. */
export function newTerminal(template?: LayoutTemplateTab) {
  const tab = buildTab(template);
  terminals.value = [...terminals.value, tab];
  lastTerminalId = tab.id;
  activeId.value = tab.id;
}

/** Clones a layout tree with fresh ids, copying each pane's name, color, and working directory. */
function cloneNode(node: LayoutNode, paneIdMap: Map<string, string>): LayoutNode {
  if (node.kind === "split") {
    return {
      kind: "split",
      id: newId("split"),
      axis: node.axis,
      weight: node.weight,
      children: node.children.map((child) => cloneNode(child, paneIdMap)),
    };
  }
  const pane = newId("pane");
  paneIdMap.set(node.id, pane);
  const name = paneNames.value[node.id];
  const color = paneColors.value[node.id];
  if (name) paneNames.value = { ...paneNames.value, [pane]: name };
  if (color) paneColors.value = { ...paneColors.value, [pane]: color };
  const from = handles.get(node.id);
  if (from) startDirs.set(pane, from.cwd().catch(() => null));
  return { kind: "pane", id: pane, weight: node.weight };
}

/** Duplicates a terminal tab right next to it, preserving its splits, names, colors, group, and working directories. */
export function duplicateTab(id: string) {
  const index = terminals.value.findIndex((tab) => tab.id === id);
  if (index === -1) return;
  const source = terminals.value[index];
  const paneIdMap = new Map<string, string>();
  const root = cloneNode(toRaw(source.root), paneIdMap);
  const copy: TerminalTab = {
    id: `term-${nextTab++}`,
    root,
    activePane: paneIdMap.get(source.activePane) ?? firstPane(root),
    ...(source.name ? { name: source.name } : {}),
    ...(source.color ? { color: source.color } : {}),
    ...(source.group ? { group: source.group } : {}),
  };
  const next = [...terminals.value];
  next.splice(index + 1, 0, copy);
  terminals.value = next;
  activate(copy.id);
}

/**
 * What a window opens with: at launch (the first window) every tab of the
 * layout set to open at launch, if any; otherwise, and in every later
 * window, one plain tab.
 */
export function openStartTabs(launch: boolean) {
  const saved = launch ? defaultLayout() : undefined;
  if (!saved) {
    currentLayout.value = null;
    newTerminal();
    return;
  }
  openLayoutTabs(saved.tabs, false);
  currentLayout.value = saved.name;
}

/**
 * Opens a layout's tabs in this window, after the tabs already open or in
 * place of them (closing their shells), and shows the first one.
 */
export function openLayoutTabs(templates: LayoutTemplateTab[], replace: boolean) {
  if (!templates.length) return;
  const opened = templates.map(buildTab);
  const groups = buildGroups(templates, opened);
  if (replace) {
    forgetPanes(terminals.value.flatMap((tab) => layout(tab.root).panes.map((pane) => pane.id)));
    renamingTab.value = null;
    renamingPane.value = null;
  }
  tabGroups.value = [...(replace ? [] : tabGroups.value), ...groups];
  terminals.value = [...(replace ? [] : terminals.value), ...opened];
  pruneGroups();
  /* The first tab that isn't tucked away in a collapsed group. */
  const first = opened.find((tab) => !groupOf(tab.group)?.collapsed);
  if (first) activate(first.id);
  else {
    lastTerminalId = opened[0].id;
    activeId.value = opened[0].id;
    const group = groupOf(opened[0].group);
    if (group) group.collapsed = false;
  }
}

/** A folder with the home folder written as `~`, so a layout still fits after moving to another account. */
function tildePath(path: string, home: string) {
  if (!home) return path;
  if (path === home) return "~";
  return path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
}

async function templateOf(node: LayoutNode, home: string): Promise<LayoutTemplateNode> {
  if (node.kind === "split") {
    const children = await Promise.all(node.children.map((child) => templateOf(child, home)));
    return { kind: "split", axis: node.axis, weight: node.weight, children };
  }
  const name = paneNames.value[node.id];
  const color = paneColors.value[node.id];
  const dir = await (handles.get(node.id)?.cwd() ?? Promise.resolve(null)).catch(() => null);
  const cwd = dir ? tildePath(dir, home) : undefined;
  return {
    kind: "pane",
    weight: node.weight,
    ...(name ? { name } : {}),
    ...(color ? { color } : {}),
    ...(cwd ? { cwd } : {}),
  };
}

/** This window's terminal tabs as a layout template, in the order they are shown, with each pane's folder. */
export async function captureLayoutTabs(): Promise<LayoutTemplateTab[]> {
  const home = await homeDir()
    .then((dir) => dir.replace(/\/+$/, ""))
    .catch(() => "");
  return Promise.all(
    terminals.value.map(async (tab) => {
      const group = groupOf(tab.group);
      return {
        ...(tab.name ? { name: tab.name } : {}),
        ...(tab.color ? { color: tab.color } : {}),
        ...(group ? { group: { name: group.name, color: group.color, ...(group.collapsed ? { collapsed: true } : {}) } } : {}),
        root: await templateOf(toRaw(tab.root), home),
      };
    }),
  );
}


function terminalTab(id: string) {
  return terminals.value.find((tab) => tab.id === id);
}

function tabOfPane(paneId: string) {
  return terminals.value.find((tab) => layout(tab.root).panes.some((pane) => pane.id === paneId));
}

/** Names a tab; a blank name goes back to following the focused pane's title. */
export function renameTab(id: string, name: string) {
  const tab = terminalTab(id);
  if (tab) tab.name = name.trim() || undefined;
}

export function setTabColor(id: string, color: string | undefined) {
  const tab = terminalTab(id);
  if (tab) tab.color = color;
}

/** The name the tab was given, if any (not the shell's title). */
export function tabName(id: string) {
  return terminalTab(id)?.name ?? "";
}

export function paneName(paneId: string) {
  return paneNames.value[paneId] ?? "";
}

export function paneColor(paneId: string) {
  return paneColors.value[paneId];
}

/** Names a pane; a blank name removes it. */
export function renamePane(paneId: string, name: string) {
  const { [paneId]: _old, ...rest } = paneNames.value;
  const trimmed = name.trim();
  paneNames.value = trimmed ? { ...rest, [paneId]: trimmed } : rest;
}

export function setPaneColor(paneId: string, color: string | undefined) {
  const { [paneId]: _old, ...rest } = paneColors.value;
  paneColors.value = color ? { ...rest, [paneId]: color } : rest;
}

/** Puts the pane's shell back in focus, e.g. after a menu or a rename closes. */
/** The text selected in a pane, for its right-click menu. */
export function paneSelection(paneId: string) {
  return handles.get(paneId)?.selection() ?? "";
}

export function focusTerminalPane(paneId?: string) {
  const id = paneId ?? activeTab()?.activePane;
  if (id) void nextTick(() => handles.get(id)?.focus());
}

/** Forgets the titles, names and colors of panes that have closed. */
function forgetPanes(ids: string[]) {
  const drop = (record: Record<string, string>) =>
    Object.fromEntries(Object.entries(record).filter(([id]) => !ids.includes(id)));
  paneTitles.value = drop(paneTitles.value);
  paneNames.value = drop(paneNames.value);
  paneColors.value = drop(paneColors.value);
}

export function setTerminalTitle(paneId: string, title: string) {
  paneTitles.value = { ...paneTitles.value, [paneId]: title };
}

/** Each tab's size in pixels, reported by its view, for the split size check. */
const tabSizes = new Map<string, { width: number; height: number }>();

export function setTabSize(tabId: string, width: number, height: number) {
  tabSizes.set(tabId, { width, height });
}

/** Whether every pane in `root` would still be usable at this tab's size. */
function fits(tabId: string, root: LayoutNode) {
  const size = tabSizes.get(tabId);
  if (!size) return true;
  return layout(root).panes.every(
    ({ rect }) => rect.w * size.width >= MIN_PANE_WIDTH && rect.h * size.height >= MIN_PANE_HEIGHT,
  );
}

/**
 * Splits the focused pane: "vertical" (⌘D) puts a new pane beside it,
 * "horizontal" (⌘⇧D) puts one below it. Only that pane is divided.
 */
export function splitActive(direction: "vertical" | "horizontal") {
  const tab = activeTab();
  if (tab) splitPaneIn(tab, tab.activePane, direction);
}

/** Splits a given pane, as from its right-click menu. */
export function splitPaneById(paneId: string, direction: "vertical" | "horizontal") {
  const tab = tabOfPane(paneId);
  if (tab) splitPaneIn(tab, paneId, direction);
}

function splitPaneIn(tab: TerminalTab, target: string, direction: "vertical" | "horizontal") {
  const axis: Axis = direction === "vertical" ? "x" : "y";
  const limit = axis === "x" ? MAX_SIDE_BY_SIDE : MAX_STACKED;
  if (siblingsAfterSplit(tab.root, target, axis) > limit) {
    showToast(`Up to ${limit} panes can sit ${axis === "x" ? "side by side" : "stacked"} in one split.`, "error");
    return;
  }
  const pane = newId("pane");
  /* Try it on a copy first, so a split that would leave a sliver changes nothing. */
  const copy: LayoutNode = JSON.parse(JSON.stringify(toRaw(tab.root)));
  const trial = splitPane(copy, target, axis, { kind: "pane", id: pane, weight: 1 }, newId("split"));
  if (!fits(tab.id, trial)) {
    showToast("There isn't room to split this pane. Make the window or pane bigger first.", "error");
    return;
  }
  /* The new pane opens in the folder the split pane's shell is in. */
  const from = handles.get(target);
  if (from) startDirs.set(pane, from.cwd().catch(() => null));
  tab.root = trial;
  tab.activePane = pane;
}

/** Closes one pane; the last pane in a tab closes the tab. */
export function closePane(paneId: string) {
  const tab = tabOfPane(paneId);
  if (!tab) return;
  if (countPanes(tab.root) > 1) forgetPanes([paneId]);
  const { root, focus } = removePane(tab.root, paneId);
  if (!root) {
    closeTab(tab.id);
    return;
  }
  tab.root = root;
  if (tab.activePane === paneId && focus) {
    tab.activePane = focus;
    if (activeId.value === tab.id) void nextTick(() => handles.get(focus)?.focus());
  }
}

/** Swaps two panes of a tab, as when one's name is dragged onto the other. The dragged pane keeps focus. */
export function swapPanesInTab(tabId: string, dragged: string, target: string) {
  const tab = terminals.value.find((item) => item.id === tabId);
  if (!tab || !swapPanes(tab.root, dragged, target)) return;
  tab.activePane = dragged;
  void nextTick(() => handles.get(dragged)?.focus());
}

/**
 * Moves pane `dragged` to one side of pane `target`, as when its name is
 * dropped on that edge of it: it leaves its place (the panes around it close
 * the gap) and splits `target`, so a pane beside another can go below it and
 * the other way round. Its shell keeps running. Nothing changes when the
 * split would go past the limits or leave a pane too small.
 */
export function movePaneInTab(tabId: string, dragged: string, target: string, side: Direction) {
  const tab = terminals.value.find((item) => item.id === tabId);
  if (!tab || dragged === target) return;
  const axis: Axis = side === "left" || side === "right" ? "x" : "y";
  const copy: LayoutNode = JSON.parse(JSON.stringify(toRaw(tab.root)));
  const { root: rest } = removePane(copy, dragged);
  if (!rest) return;
  const limit = axis === "x" ? MAX_SIDE_BY_SIDE : MAX_STACKED;
  if (siblingsAfterSplit(rest, target, axis) > limit) {
    showToast(`Up to ${limit} panes can sit ${axis === "x" ? "side by side" : "stacked"} in one split.`, "error");
    return;
  }
  const before = side === "left" || side === "up";
  const trial = splitPane(rest, target, axis, { kind: "pane", id: dragged, weight: 1 }, newId("split"), before);
  if (!fits(tab.id, trial)) {
    showToast("There isn't room to put the pane there. Make the window or pane bigger first.", "error");
    return;
  }
  tab.root = trial;
  tab.activePane = dragged;
  void nextTick(() => handles.get(dragged)?.focus());
}

/** Moves focus to the pane next to the focused one (⌘⌥ + arrow). */
export function focusNeighbor(direction: Direction) {
  const tab = activeTab();
  if (!tab) return;
  const target = neighborOf(tab.root, tab.activePane, direction);
  if (!target) return;
  tab.activePane = target;
  handles.get(target)?.focus();
}

function isUtilityView(id: string) {
  return id === SETTINGS_TAB_ID || id === CHANGELOG_TAB_ID;
}

function returnToTerminal() {
  const target =
    terminals.value.find((tab) => tab.id === lastTerminalId) ??
    terminals.value.find((tab) => !groupOf(tab.group)?.collapsed) ??
    terminals.value[0];
  if (target) activate(target.id);
}

export function openSettings(section: SettingsSection = settingsSection.value) {
  settingsSection.value = section;
  activate(SETTINGS_TAB_ID);
}

export function toggleSettings() {
  if (activeId.value === SETTINGS_TAB_ID) returnToTerminal();
  else openSettings();
}

export function openChangelog() {
  activate(CHANGELOG_TAB_ID);
}

export function toggleChangelog() {
  if (activeId.value === CHANGELOG_TAB_ID) returnToTerminal();
  else openChangelog();
}

export function moveTab(id: string, targetId: string) {
  const from = terminals.value.findIndex((tab) => tab.id === id);
  const to = terminals.value.findIndex((tab) => tab.id === targetId);
  if (from === -1 || to === -1 || from === to) return;
  const next = [...terminals.value];
  const [tab] = next.splice(from, 1);
  next.splice(to, 0, tab);
  /*
   * Dropped between two tabs of one group, the tab joins it. Next to its own
   * group it stays in it; anywhere else it leaves, so a group's tabs stay together.
   */
  const before = next[to - 1]?.group;
  const after = next[to + 1]?.group;
  if (before && before === after) tab.group = before;
  else if (tab.group && tab.group !== before && tab.group !== after) tab.group = undefined;
  terminals.value = next;
  pruneGroups();
}

export function isReorderable(id: string) {
  return terminals.value.some((tab) => tab.id === id);
}

function groupOf(id: string | undefined) {
  return id ? tabGroups.value.find((group) => group.id === id) : undefined;
}

/** The tabs shown in the tab bar: all but those in collapsed groups. */
export const visibleTabs = computed(() => tabs.value.filter((tab) => !groupOf(tab.group)?.collapsed));

/** Drops groups that no longer have any tabs. */
function pruneGroups() {
  const used = new Set(terminals.value.map((tab) => tab.group).filter(Boolean));
  if (tabGroups.value.some((group) => !used.has(group.id))) {
    tabGroups.value = tabGroups.value.filter((group) => used.has(group.id));
  }
}

/** A color for a new group: the first one no group uses yet, else the next in turn. */
export function nextGroupColor() {
  const used = new Set(tabGroups.value.map((group) => group.color));
  const free = LABEL_COLORS.find((color) => !used.has(color.id));
  return (free ?? LABEL_COLORS[tabGroups.value.length % LABEL_COLORS.length]).id;
}

/**
 * Folds terminal tabs into a new group with this name and color, gathered
 * where the first of them is, in their current order. Tabs taken from other
 * groups leave them. Returns the new group's id.
 */
export function groupTabs(ids: string[], name: string, color: string) {
  const chosen = terminals.value.filter((tab) => ids.includes(tab.id));
  if (!chosen.length) return null;
  const group: TabGroup = { id: newId("group"), name: name.trim(), color, collapsed: false };
  tabGroups.value = [...tabGroups.value, group];
  const at = terminals.value.indexOf(chosen[0]);
  const rest = terminals.value.filter((tab) => !chosen.includes(tab));
  const insertAt = rest.filter((tab) => terminals.value.indexOf(tab) < at).length;
  for (const tab of chosen) tab.group = group.id;
  /* Not inside another group's run of tabs: past its end, so that group stays together. */
  let index = insertAt;
  const split = rest[index - 1]?.group;
  while (split && rest[index]?.group === split) index++;
  rest.splice(index, 0, ...chosen);
  terminals.value = rest;
  pruneGroups();
  return group.id;
}

export function renameGroup(id: string, name: string) {
  const group = groupOf(id);
  if (group) group.name = name.trim();
}

export function setGroupColor(id: string, color: string | undefined) {
  const group = groupOf(id);
  if (group && color) group.color = color;
}

/**
 * Shows or hides a group's tabs. Collapsing the group of the tab that's
 * showing moves to the nearest tab outside it, or opens a new tab when there
 * is none.
 */
export function toggleGroup(id: string) {
  const group = groupOf(id);
  if (!group) return;
  if (group.collapsed) {
    group.collapsed = false;
    return;
  }
  const list = tabs.value;
  const activeIndex = list.findIndex((tab) => tab.id === activeId.value);
  const showing = list[activeIndex];
  group.collapsed = true;
  if (showing?.group !== id) return;
  const outside = (tab: AppTab) => !groupOf(tab.group)?.collapsed;
  const after = list.slice(activeIndex + 1).find(outside);
  const before = [...list.slice(0, activeIndex)].reverse().find(outside);
  const next = after ?? before;
  if (next) activate(next.id);
  else newTerminal();
}

/** Removes a group, leaving its tabs as ordinary tabs where they are. */
export function ungroup(id: string) {
  for (const tab of terminals.value) if (tab.group === id) tab.group = undefined;
  tabGroups.value = tabGroups.value.filter((group) => group.id !== id);
}

/** Closes a group and every tab in it, with their shells. */
export function closeGroup(id: string) {
  const ids = terminals.value.filter((tab) => tab.group === id).map((tab) => tab.id);
  tabGroups.value = tabGroups.value.filter((group) => group.id !== id);
  closeTabs(ids);
}

/** Takes one tab out of its group; it moves just past the group so the rest stay together. */
export function removeFromGroup(tabId: string) {
  const tab = terminalTab(tabId);
  if (!tab?.group) return;
  const group = tab.group;
  const rest = terminals.value.filter((item) => item !== tab);
  let last = -1;
  rest.forEach((item, index) => {
    if (item.group === group) last = index;
  });
  tab.group = undefined;
  rest.splice(last + 1, 0, tab);
  terminals.value = rest;
  pruneGroups();
}

export function groupById(id: string) {
  return groupOf(id);
}

/** Steps through the tabs as they are shown, wrapping at either end. */
export function cycleTab(step: 1 | -1) {
  const list = visibleTabs.value;
  if (!list.length) return;
  const index = list.findIndex((tab) => tab.id === activeId.value);
  if (index === -1) {
    activate(step === 1 ? list[0].id : list[list.length - 1].id);
    return;
  }
  if (list.length < 2) return;
  activate(list[(index + step + list.length) % list.length].id);
}

export function activateIndex(index: number) {
  const list = visibleTabs.value;
  const tab = index === -1 ? list[list.length - 1] : list[index];
  if (tab) activate(tab.id);
}

/**
 * Closes a tab, with every pane in it, and shows its neighbour. With nothing
 * left the window closes; closing the last window quits the app, the same as
 * in Terminal. When Dispatch keeps running in the background the last window
 * hides instead, with a fresh tab ready for the next time it is shown.
 */
export function closeTab(id: string) {
  const list = tabs.value;
  const index = list.findIndex((tab) => tab.id === id);
  if (index === -1) return;
  const closing = terminalTab(id);
  if (closing) forgetPanes(layout(closing.root).panes.map((pane) => pane.id));
  terminals.value = terminals.value.filter((tab) => tab.id !== id);
  pruneGroups();
  if (renamingTab.value === id) renamingTab.value = null;

  const remaining = tabs.value;
  if (!remaining.length) {
    void api
      .closeWindow()
      .then((hidden) => hidden && openStartTabs(false))
      .catch(() => getCurrentWindow().close());
    return;
  }
  if (activeId.value === id) {
    /* The nearest tab that's showing, rather than one inside a collapsed group. */
    const shown = (tab: AppTab) => !groupOf(tab.group)?.collapsed;
    const neighbor =
      remaining.slice(index).find(shown) ??
      [...remaining.slice(0, index)].reverse().find(shown) ??
      remaining[index] ??
      remaining[index - 1];
    activate(neighbor.id);
  }
}

/** Closes several tabs, as for a group or a selection. */
export function closeTabs(ids: string[]) {
  for (const id of ids) closeTab(id);
}

/** ⌘W: leaves Settings/Change Log, closes the focused pane if split, otherwise closes the tab. */
export function closeActive() {
  if (isUtilityView(activeId.value)) {
    returnToTerminal();
    return;
  }
  const tab = activeTab();
  const paneCount = tab ? countPanes(tab.root) : 0;
  if (tab && paneCount > 1) closePane(tab.activePane);
  else closeTab(activeId.value);
}
