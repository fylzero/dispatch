<script setup lang="ts">
import { openUrl } from "@tauri-apps/plugin-opener";
import { onMounted, ref } from "vue";
import { defaultShellPath } from "../../api";
import { settings, updateSettings } from "../../settings";

/* The shell a blank setting starts, shown as the placeholder so it's clear what blank means. */
const defaultShell = ref("");
onMounted(async () => {
  try {
    defaultShell.value = await defaultShellPath();
  } catch {
    /* Leave the generic placeholder. */
  }
});

const SCROLLBACK_MIN = 500;
const SCROLLBACK_MAX = 1_000_000;
const GITHUB_URL = "https://github.com/fylzero/dispatch";

async function openGitHub() {
  try {
    await openUrl(GITHUB_URL);
  } catch {
    /* stay quiet if the OS cannot open the URL */
  }
}

function onShell(event: Event) {
  updateSettings({ shell: (event.target as HTMLInputElement).value.trim() });
}

function onStartDirectory(event: Event) {
  updateSettings({ startDirectory: (event.target as HTMLInputElement).value.trim() || "~" });
}

function onScrollback(event: Event) {
  const input = event.target as HTMLInputElement;
  const value = Math.round(Number(input.value));
  if (!Number.isFinite(value)) {
    input.value = String(settings.value.scrollback);
    return;
  }
  const clamped = Math.min(SCROLLBACK_MAX, Math.max(SCROLLBACK_MIN, value));
  input.value = String(clamped);
  updateSettings({ scrollback: clamped });
}

function maxScrollback() {
  updateSettings({ scrollback: SCROLLBACK_MAX });
}
</script>

<template>
  <div class="settings-pane settings-form-page">
    <div class="settings-inner">
      <div class="settings-header">
        <div>
          <div class="brand">General</div>
          <p class="muted tiny">Background behavior, updates, the shell and folder new tabs start in, and how much history they keep.</p>
        </div>
      </div>

      <section class="settings-card">
        <div class="settings-row">
          <div class="settings-row-copy">
            <h3>Keep running in the background</h3>
            <p class="muted tiny">
              Closing the window or quitting hides Dispatch and keeps your tabs running, so the hotkey brings them
              straight back. Quit from the menu bar icon to really quit.
            </p>
          </div>
          <button
            class="switch"
            :class="{ on: settings.keepRunningInBackground }"
            type="button"
            role="switch"
            :aria-checked="settings.keepRunningInBackground"
            aria-label="Keep running in the background"
            @click="updateSettings({ keepRunningInBackground: !settings.keepRunningInBackground })"
          >
            <span class="switch-track" aria-hidden="true">
              <span class="switch-knob" />
            </span>
            {{ settings.keepRunningInBackground ? "On" : "Off" }}
          </button>
        </div>
        <div class="settings-row">
          <div class="settings-row-copy">
            <h3>Check for updates automatically</h3>
            <p class="muted tiny">
              Looks for a new version when Dispatch starts and every few hours. You get a notification when one is
              ready, and Dispatch asks before installing it.
            </p>
          </div>
          <button
            class="switch"
            :class="{ on: settings.autoCheckUpdates }"
            type="button"
            role="switch"
            :aria-checked="settings.autoCheckUpdates"
            aria-label="Check for updates automatically"
            @click="updateSettings({ autoCheckUpdates: !settings.autoCheckUpdates })"
          >
            <span class="switch-track" aria-hidden="true">
              <span class="switch-knob" />
            </span>
            {{ settings.autoCheckUpdates ? "On" : "Off" }}
          </button>
        </div>
        <div class="settings-row">
          <div class="settings-row-copy">
            <h3>Default shell</h3>
            <p class="muted tiny">The program new tabs run. Leave blank to use your account's shell. Applies to new tabs.</p>
          </div>
          <div class="settings-control settings-text">
            <input
              type="text"
              :value="settings.shell"
              :placeholder="defaultShell || 'Your account\'s shell'"
              autocapitalize="off"
              autocorrect="off"
              autocomplete="off"
              spellcheck="false"
              @change="onShell"
            />
          </div>
        </div>
        <div class="settings-row">
          <div class="settings-row-copy">
            <h3>Starting directory</h3>
            <p class="muted tiny">Folder new tabs open in. ~ is your home folder, which is also used if this one is missing.</p>
          </div>
          <div class="settings-control settings-text">
            <input
              type="text"
              :value="settings.startDirectory"
              placeholder="~"
              autocapitalize="off"
              autocorrect="off"
              autocomplete="off"
              spellcheck="false"
              @change="onStartDirectory"
            />
          </div>
        </div>
        <div class="settings-row">
          <div class="settings-row-copy">
            <h3>Scrollback</h3>
            <p class="muted tiny">Lines each tab keeps above the screen, up to a million for long logs. More lines use more memory once a tab fills them.</p>
          </div>
          <div class="settings-fields scrollback-fields">
            <button
              type="button"
              class="link-button"
              :disabled="settings.scrollback >= SCROLLBACK_MAX"
              title="Keep as many lines as Dispatch allows"
              @click="maxScrollback"
            >
              Max
            </button>
            <label class="settings-field">
              <span class="visually-hidden">Scrollback lines</span>
              <input
                type="number"
                :min="SCROLLBACK_MIN"
                :max="SCROLLBACK_MAX"
                step="500"
                :value="settings.scrollback"
                @change="onScrollback"
              />
            </label>
          </div>
        </div>
      </section>

      <section class="settings-card about-card">
        <img src="/app-icon.png" alt="Dispatch" class="about-mascot" />
        <div class="about-body">
          <div class="about-head">
            <div class="about-title">Dispatch</div>
            <button
              class="about-github"
              type="button"
              title="Open Dispatch on GitHub"
              aria-label="Open Dispatch on GitHub"
              @click="openGitHub"
            >
              <svg viewBox="0 0 16 16" aria-hidden="true">
                <path
                  d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27s1.36.09 2 .27c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8"
                />
              </svg>
            </button>
          </div>
          <p class="muted">
            Simple, lightweight, open source terminal for macOS, Windows, and Linux. Part of the RazorKode tool suite
            alongside Shipyard, Recon, Lockshot, Conduit, and Airwave.
          </p>
          <p class="muted small-copy">MIT License · Copyright © 2026 RazorKode LLC</p>
        </div>
      </section>
    </div>
  </div>
</template>

<style scoped>
.scrollback-fields {
  align-items: center;
}
</style>
