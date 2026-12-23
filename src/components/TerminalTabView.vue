<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import NameLabel from "./NameLabel.vue";
import TerminalPane from "./TerminalPane.vue";
import { colorRgb } from "../colors";
import { openContextMenu } from "../contextMenu";
import { isMac } from "../platform";
import { settings } from "../settings";
import { type Direction, type PlacedDivider, layout } from "../splits";
import {
  MIN_PANE_HEIGHT,
  MIN_PANE_WIDTH,
  type TerminalTab,
  closePane,
  closeTab,
  dividerDragging,
  dropTargetPane,
  focusPane,
  focusTerminalPane,
  movePaneInTab,
  paneColor,
  paneName,
  paneSelection,
  renamePane,
  renamingPane,
  setPaneColor,
  setTabSize,
  splitPaneById,
  swapPanesInTab,
} from "../tabs";

const props = defineProps<{ tab: TerminalTab; visible: boolean }>();

const root = ref<HTMLElement | null>(null);
const placed = computed(() => layout(props.tab.root));
/*
 * Panes are listed in a fixed order (by id) and positioned absolutely, so
 * when a split reshapes the tree no pane moves to a new parent element, which
 * would restart its shell.
 */
const panes = computed(() =>
  [...placed.value.panes].sort((a, b) => a.id.localeCompare(b.id, undefined, { numeric: true })),
);
const split = computed(() => placed.value.panes.length > 1);
const resizing = ref<"x" | "y" | null>(null);
const resizeIndicator = ref<{ key: string; label: string; snapped: boolean } | null>(null);

/** Canonical split fractions a dragged divider gently locks onto. */
const SNAP_RATIOS = [0.25, 1 / 3, 0.5, 2 / 3, 0.75] as const;
/** Distance in pixels within which a dragged divider snaps to a canonical ratio. */
const SNAP_THRESHOLD_PX = 8;

function formatSplitPct(share: number): string {
  if (Math.abs(share - 1 / 3) < 1e-4) return "33.3%";
  if (Math.abs(share - 2 / 3) < 1e-4) return "66.7%";
  return `${Math.round(share * 100)}%`;
}

const pct = (value: number) => `${value * 100}%`;

function paneStyle(rect: { x: number; y: number; w: number; h: number }) {
  return { left: pct(rect.x), top: pct(rect.y), width: pct(rect.w), height: pct(rect.h) };
}

function dividerStyle(divider: PlacedDivider) {
  return divider.axis === "x"
    ? { left: pct(divider.at), top: pct(divider.from), height: pct(divider.span) }
    : { top: pct(divider.at), left: pct(divider.from), width: pct(divider.span) };
}

let stopDrag: (() => void) | undefined;

/**
 * Drags a divider. The two panes (or groups) on either side trade weight, so
 * nothing else in the tab moves, and neither may shrink past the minimum.
 */
function startResize(event: PointerEvent, divider: PlacedDivider) {
  if (event.button !== 0 || !root.value) return;
  event.preventDefault();
  const children = divider.split.children;
  const a = children[divider.index];
  const b = children[divider.index + 1];
  const sum = children.reduce((total, child) => total + child.weight, 0);
  const box = root.value.getBoundingClientRect();
  const size = divider.axis === "x" ? divider.area.w * box.width : divider.area.h * box.height;
  const minPx = divider.axis === "x" ? MIN_PANE_WIDTH : MIN_PANE_HEIGHT;
  const min = Math.min((minPx / size) * sum, (a.weight + b.weight) / 2);
  const start = divider.axis === "x" ? event.clientX : event.clientY;
  const pair = a.weight + b.weight;
  const startA = a.weight;
  const before = children.slice(0, divider.index).reduce((total, child) => total + child.weight, 0);
  const snapTargets: number[] = [];
  for (const ratio of SNAP_RATIOS) {
    for (const candidate of [ratio * sum - before, ratio * sum, pair - ratio * sum]) {
      if (candidate < min - 1e-6 || candidate > pair - min + 1e-6) continue;
      const clamped = Math.min(pair - min, Math.max(min, candidate));
      if (!snapTargets.some((existing) => Math.abs(existing - clamped) < 1e-5 * sum)) {
        snapTargets.push(clamped);
      }
    }
  }
  resizing.value = divider.axis;
  dividerDragging.value = true;

  const onMove = (move: PointerEvent) => {
    const delta = (((divider.axis === "x" ? move.clientX : move.clientY) - start) / size) * sum;
    const raw = Math.min(pair - min, Math.max(min, startA + delta));
    let next = raw;
    let snapped = false;
    if (!move.altKey) {
      let bestTarget: number | null = null;
      let bestDist = SNAP_THRESHOLD_PX;
      for (const target of snapTargets) {
        const distPx = (Math.abs(raw - target) / sum) * size;
        if (distPx <= bestDist) {
          bestDist = distPx;
          bestTarget = target;
        }
      }
      if (bestTarget !== null) {
        next = bestTarget;
        snapped = true;
      }
    }
    a.weight = next;
    b.weight = pair - next;
    const shareA = next / sum;
    const shareB = (pair - next) / sum;
    let label: string;
    if (children.length === 2 && !snapped) {
      const aRound = Math.round(shareA * 100);
      label = `${aRound}% / ${100 - aRound}%`;
    } else {
      label = `${formatSplitPct(shareA)} / ${formatSplitPct(shareB)}`;
    }
    resizeIndicator.value = { key: divider.key, label, snapped };
  };
  const onUp = () => {
    resizing.value = null;
    resizeIndicator.value = null;
    dividerDragging.value = false;
    window.removeEventListener("pointermove", onMove);
    window.removeEventListener("pointerup", onUp);
    window.removeEventListener("pointercancel", onUp);
    stopDrag = undefined;
  };
  window.addEventListener("pointermove", onMove);
  window.addEventListener("pointerup", onUp);
  window.addEventListener("pointercancel", onUp);
  stopDrag = onUp;
}

/**
 * Centers a divider between the two panes (or groups) on either side of it,
 * splitting their combined weight evenly without moving anything else.
 */
function centerDivider(divider: PlacedDivider) {
  const children = divider.split.children;
  const a = children[divider.index];
  const b = children[divider.index + 1];
  if (!a || !b) return;
  const half = (a.weight + b.weight) / 2;
  a.weight = half;
  b.weight = half;
}

/*
 * Dragging a pane's name onto another pane moves it there. Near an edge of
 * the pane under the pointer, that half lights up and dropping puts the pane
 * on that side, splitting the other one (so side by side can become stacked
 * and back); in the middle the whole pane lights up and dropping swaps the
 * two. The drag starts once the pointer has moved a few pixels, so a click or
 * double click (to rename) on the name still works.
 *
 * There is one zone for the whole tab, not one per pane, so it glides from
 * spot to spot and snaps into each instead of blinking off and on. The pane
 * under the pointer comes from the layout rather than the element there, so
 * crossing a divider doesn't lose it. A chip with the pane's name follows the
 * pointer.
 */
const PANE_DRAG_THRESHOLD = 5;
/** How far in from a pane's edge (as a share of its size) still drops on that side. */
const EDGE_ZONE = 0.3;
type DropZone = Direction | "center";
type PaneDrop = { id: string; zone: DropZone };
const movingPane = ref<string | null>(null);
const paneDrop = ref<PaneDrop | null>(null);
/** Where the zone last was, so it fades out in place rather than jumping. */
const shownDrop = ref<PaneDrop | null>(null);
/** Off for the frame the zone first appears, so it doesn't fly in from its last spot. */
const zoneGlides = ref(false);
const ghost = ref({ x: 0, y: 0 });
let panePress: { id: string; x: number; y: number } | null = null;

function dropAt(x: number, y: number): PaneDrop | null {
  const box = root.value?.getBoundingClientRect();
  if (!box || !box.width || !box.height) return null;
  const px = (x - box.left) / box.width;
  const py = (y - box.top) / box.height;
  const pane = placed.value.panes.find(
    ({ rect }) => px >= rect.x && px < rect.x + rect.w && py >= rect.y && py < rect.y + rect.h,
  );
  if (!pane || pane.id === movingPane.value) return null;
  const rx = (px - pane.rect.x) / pane.rect.w;
  const ry = (py - pane.rect.y) / pane.rect.h;
  const edges: [Direction, number][] = [
    ["left", rx],
    ["right", 1 - rx],
    ["up", ry],
    ["down", 1 - ry],
  ];
  const [side, distance] = edges.reduce((best, edge) => (edge[1] < best[1] ? edge : best));
  return { id: pane.id, zone: distance <= EDGE_ZONE ? side : "center" };
}

function setDrop(drop: PaneDrop | null) {
  const current = paneDrop.value;
  if (drop?.id === current?.id && drop?.zone === current?.zone) return;
  if (drop && !current) {
    /* Appearing: jump straight to the spot, then glide from there on. */
    zoneGlides.value = false;
    shownDrop.value = drop;
    requestAnimationFrame(() => requestAnimationFrame(() => (zoneGlides.value = !!paneDrop.value)));
  } else if (drop) {
    shownDrop.value = drop;
  }
  paneDrop.value = drop;
}

const ZONE_GAP = 4;

const dropZoneStyle = computed(() => {
  const drop = shownDrop.value;
  const rect = drop && placed.value.panes.find((pane) => pane.id === drop.id)?.rect;
  if (!drop || !rect) return { display: "none" };
  let { x, y, w, h } = rect;
  if (drop.zone === "left" || drop.zone === "right") w /= 2;
  if (drop.zone === "right") x += w;
  if (drop.zone === "up" || drop.zone === "down") h /= 2;
  if (drop.zone === "down") y += h;
  return {
    left: `calc(${pct(x)} + ${ZONE_GAP}px)`,
    top: `calc(${pct(y)} + ${ZONE_GAP}px)`,
    width: `calc(${pct(w)} - ${ZONE_GAP * 2}px)`,
    height: `calc(${pct(h)} - ${ZONE_GAP * 2}px)`,
  };
});

function startPaneMove(event: PointerEvent, paneId: string) {
  if (event.button !== 0 || !split.value || renamingPane.value === paneId) return;
  panePress = { id: paneId, x: event.clientX, y: event.clientY };
  shownDrop.value = null;
  window.addEventListener("pointermove", onPaneMove);
  window.addEventListener("pointerup", endPaneMove);
  window.addEventListener("pointercancel", cancelPaneMove);
}

function onPaneMove(event: PointerEvent) {
  if (!panePress) return;
  if (!movingPane.value) {
    if (Math.hypot(event.clientX - panePress.x, event.clientY - panePress.y) < PANE_DRAG_THRESHOLD) return;
    movingPane.value = panePress.id;
  }
  ghost.value = { x: event.clientX, y: event.clientY };
  setDrop(dropAt(event.clientX, event.clientY));
}

function endPaneMove(event: PointerEvent) {
  const dragged = movingPane.value;
  const drop = dragged ? dropAt(event.clientX, event.clientY) : null;
  cancelPaneMove();
  if (!dragged || !drop) return;
  if (drop.zone === "center") swapPanesInTab(props.tab.id, dragged, drop.id);
  else movePaneInTab(props.tab.id, dragged, drop.id, drop.zone);
}

function cancelPaneMove() {
  panePress = null;
  movingPane.value = null;
  paneDrop.value = null;
  zoneGlides.value = false;
  window.removeEventListener("pointermove", onPaneMove);
  window.removeEventListener("pointerup", endPaneMove);
  window.removeEventListener("pointercancel", cancelPaneMove);
}

const SPLIT_RIGHT_HINT = isMac ? "⌘D" : "Ctrl+Shift+D";
const SPLIT_DOWN_HINT = isMac ? "⌘⇧D" : "Ctrl+Shift+E";
const COPY_HINT = isMac ? "⌘C" : "Ctrl+Shift+C";
const CLOSE_HINT = isMac ? "⌘W" : "Ctrl+Shift+W";

function onPaneContextMenu(event: MouseEvent, paneId: string) {
  /* Taken now, so Copy puts on the clipboard what was selected when the menu opened. */
  const selected = paneSelection(paneId);
  focusPane(props.tab.id, paneId);
  openContextMenu(event, [
    ...(selected
      ? ([
          {
            kind: "item",
            label: "Copy",
            hint: COPY_HINT,
            action: () => void navigator.clipboard.writeText(selected).catch(() => undefined),
          },
          { kind: "separator" },
        ] as const)
      : []),
    { kind: "item", label: paneName(paneId) ? "Rename Pane…" : "Name Pane…", action: () => startRename(paneId) },
    { kind: "colors", label: "Pane Color", value: paneColor(paneId), pick: (color) => setPaneColor(paneId, color) },
    { kind: "separator" },
    { kind: "item", label: "Split Right", hint: SPLIT_RIGHT_HINT, action: () => splitPaneById(paneId, "vertical") },
    { kind: "item", label: "Split Down", hint: SPLIT_DOWN_HINT, action: () => splitPaneById(paneId, "horizontal") },
    { kind: "separator" },
    {
      kind: "item",
      label: split.value ? "Close Pane" : "Close Tab",
      hint: CLOSE_HINT,
      danger: true,
      action: () => (split.value ? closePane(paneId) : closeTab(props.tab.id)),
    },
  ]);
}

/* Naming a pane in place, in the strip at its top: Enter or clicking away keeps it, Escape drops it. */
const renameDraft = ref("");
const renameInput = ref<HTMLInputElement | null>(null);
const setRenameInput = (el: unknown) => {
  renameInput.value = el instanceof HTMLInputElement ? el : null;
};

function startRename(paneId: string) {
  renameDraft.value = paneName(paneId);
  renamingPane.value = paneId;
}

watch(renamingPane, async (id) => {
  if (!id || !panes.value.some((pane) => pane.id === id)) return;
  await nextTick();
  renameInput.value?.focus();
  renameInput.value?.select();
});

function finishRename(save: boolean) {
  const id = renamingPane.value;
  if (!id) return;
  if (save) renamePane(id, renameDraft.value);
  renamingPane.value = null;
  renameDraft.value = "";
  focusTerminalPane(id);
}

function onRenameKeydown(event: KeyboardEvent) {
  if (event.key === "Enter") {
    event.preventDefault();
    finishRename(true);
  } else if (event.key === "Escape") {
    event.preventDefault();
    finishRename(false);
  }
}

function paneTint(paneId: string) {
  const rgb = colorRgb(paneColor(paneId));
  return rgb ? { "--pane-rgb": rgb } : undefined;
}

let observer: ResizeObserver | undefined;

onMounted(() => {
  if (!root.value) return;
  observer = new ResizeObserver(([entry]) => {
    const { width, height } = entry.contentRect;
    if (width && height) setTabSize(props.tab.id, width, height);
  });
  observer.observe(root.value);
});

onBeforeUnmount(() => {
  stopDrag?.();
  cancelPaneMove();
  observer?.disconnect();
});
</script>

<template>
  <div ref="root" class="split-root" :class="{ split, [`resizing-${resizing}`]: resizing, 'moving-pane': movingPane }">
    <div
      v-for="pane in panes"
      :key="pane.id"
      class="split-pane"
      :class="{
        focused: tab.activePane === pane.id,
        'drop-target': dropTargetPane === pane.id,
        tinted: paneColor(pane.id),
        moving: movingPane === pane.id,
      }"
      :data-pane-id="pane.id"
      :style="[paneStyle(pane.rect), paneTint(pane.id)]"
      @pointerdown="focusPane(tab.id, pane.id)"
      @focusin="focusPane(tab.id, pane.id)"
      @contextmenu="onPaneContextMenu($event, pane.id)"
    >
      <div
        v-if="paneName(pane.id) || renamingPane === pane.id"
        class="pane-header"
        :class="[`label-${settings.paneLabelStyle}`, `align-${settings.paneLabelAlign}`, { renaming: renamingPane === pane.id }]"
        @pointerdown="startPaneMove($event, pane.id)"
        @dblclick="startRename(pane.id)"
      >
        <div class="pane-label">
          <input
            v-if="renamingPane === pane.id"
            :ref="setRenameInput"
            v-model="renameDraft"
            class="pane-rename"
            type="text"
            spellcheck="false"
            autocomplete="off"
            placeholder="Pane name"
            aria-label="Pane name"
            @keydown.stop="onRenameKeydown"
            @blur="finishRename(true)"
            @pointerdown.stop
          />
          <span v-else class="pane-name" :title="paneName(pane.id)"><NameLabel :text="paneName(pane.id)" /></span>
        </div>
      </div>
      <TerminalPane :id="pane.id" :active="visible && tab.activePane === pane.id" />
    </div>
    <div
      v-for="divider in placed.dividers"
      :key="divider.key"
      class="split-divider"
      :class="[
        divider.axis === 'x' ? 'col' : 'row',
        {
          dragging: resizeIndicator?.key === divider.key,
          snapped: resizeIndicator?.key === divider.key && resizeIndicator.snapped,
        },
      ]"
      :style="dividerStyle(divider)"
      role="separator"
      :aria-orientation="divider.axis === 'x' ? 'vertical' : 'horizontal'"
      @pointerdown="startResize($event, divider)"
      @dblclick="centerDivider(divider)"
    >
      <div
        v-if="resizeIndicator?.key === divider.key"
        class="split-snap-badge"
        :class="{ snapped: resizeIndicator.snapped }"
        aria-hidden="true"
      >
        {{ resizeIndicator.label }}
      </div>
    </div>
    <div
      v-if="movingPane"
      class="pane-drop-zone"
      :class="{ shown: paneDrop, glides: zoneGlides }"
      :style="dropZoneStyle"
      aria-hidden="true"
    />
    <div
      v-if="movingPane"
      class="pane-drag-ghost"
      :style="{ transform: `translate(${ghost.x + 12}px, ${ghost.y + 12}px)` }"
      aria-hidden="true"
    >
      <NameLabel :text="paneName(movingPane)" />
    </div>
  </div>
</template>
