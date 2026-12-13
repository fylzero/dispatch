import { listen } from "@tauri-apps/api/event";
import type { GitStatusEvent } from "./api";

export interface GitStatusUpdate {
  branch: string;
  changes: number | null;
}

type Handler = (status: GitStatusUpdate) => void;

const handlers = new Map<string, Handler>();
let listening = false;

function ensureListening() {
  if (listening) return;
  listening = true;
  void listen<GitStatusEvent>("git-status-changed", ({ payload }) => {
    const update: GitStatusUpdate = { branch: payload.branch, changes: payload.changes };
    for (const id of payload.sessions) {
      handlers.get(id)?.(update);
    }
  });
}

/** Registers a pane's terminal session to receive git status updates for its repo. */
export function registerGitSync(sessionId: string, handler: Handler) {
  ensureListening();
  handlers.set(sessionId, handler);
  return () => {
    if (handlers.get(sessionId) === handler) handlers.delete(sessionId);
  };
}
