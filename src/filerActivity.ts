import { useSyncExternalStore } from "react";

import * as api from "./api";
import { useStore } from "./store";

export interface FilerTransferItem {
  id: string;
  name: string;
  transferred: number;
  total: number;
  status: "queued" | "running" | "complete" | "error" | "cancelled";
  error?: string;
}

export interface FilerTransferState {
  // Sync is an editor save sent back to the server; stage is the temporary
  // download needed by a Windows/Linux drag out; copy is a local file drop.
  kind: "upload" | "download" | "sync" | "stage" | "copy";
  name: string;
  transferred: number;
  total: number;
  bytesPerSecond: number;
  status: "running" | "complete" | "error" | "cancelled";
  cancellable: boolean;
  items: FilerTransferItem[];
}

export interface FilerQueueJob {
  name: string;
  run: (transfer: FilerTransfer) => Promise<void>;
}

interface PendingQueueEntry {
  itemId: string;
  job: FilerQueueJob;
}

interface ActiveQueue {
  kind: FilerTransferState["kind"];
  cancellable: boolean;
  pending: PendingQueueEntry[];
  errors: string[];
  completedAny: boolean;
  callbacks: Array<() => void>;
}

interface ActivityState {
  working: boolean;
  error: string | null;
  transfer: FilerTransferState | null;
  refreshVersion: number;
}

const EMPTY: ActivityState = {
  working: false,
  error: null,
  transfer: null,
  refreshVersion: 0,
};
const activities = new Map<string, FilerActivity>();
const syncs = new Map<string, FilerTransfer>();
let nextItemSerial = 0;

function formatQueueError(
  name: string,
  error: unknown,
  includeName: boolean,
): string {
  const text = String(error);
  if (!includeName || text.startsWith(`${name}:`)) return text;
  return `${name}: ${text}`;
}

/** One Filer source: an SSH session id, or "" for the local filesystem. */
export class FilerActivity {
  private state = EMPTY;
  private listeners = new Set<() => void>();
  private current: FilerTransfer | null = null;
  private queue: ActiveQueue | null = null;
  private clearTimer: ReturnType<typeof setTimeout> | null = null;
  private disposed = false;
  private workSerial = 0;

  constructor(readonly source: string) {}

  getSnapshot = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private update(patch: Partial<ActivityState>) {
    if (this.disposed) return;
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
  }
  setError = (error: string | null) => this.update({ error });

  isConnected() {
    return (
      !this.disposed &&
      (!this.source ||
        useStore
          .getState()
          .tabs.some(
            (tab) => tab.info.id === this.source && tab.state === "connected",
          ))
    );
  }

  /**
   * Whether `enqueue` can accept `kind` right now. Upload and local-copy
   * batches accept additional files while a queue of the same kind is
   * already running; other transfers require the channel to be idle.
   */
  canAcceptTransfer(kind: FilerTransferState["kind"]) {
    if (!this.isConnected()) return false;
    const active = this.state.transfer;
    if (!active || active.status !== "running") return true;
    if (active.kind === "sync") return true;
    return (
      (kind === "upload" || kind === "copy") &&
      this.queue !== null &&
      this.queue.kind === kind
    );
  }

  /** Only the latest directory request may finish the current busy state. */
  beginWork() {
    const serial = ++this.workSerial;
    const current = () => !this.disposed && serial === this.workSerial;
    this.update({ working: true });
    return {
      current,
      finish: () => {
        if (current()) this.update({ working: false });
      },
    };
  }

  beginTransfer(
    kind: FilerTransferState["kind"],
    name: string,
    cancellable = false,
  ) {
    const transfer = new FilerTransfer(
      this,
      cancellable ? api.newTransferId() : undefined,
    );
    if (!this.isConnected()) return transfer;
    this.stopTimer();
    this.queue = null;
    this.current = transfer;
    this.update({
      transfer: {
        kind,
        name,
        transferred: 0,
        total: 0,
        bytesPerSecond: 0,
        status: "running",
        cancellable,
        items: [],
      },
    });
    return transfer;
  }

  /**
   * Queues one or more items to transfer sequentially, or appends them to an
   * active upload / local-copy queue so extra drops and file-picker choices
   * join the running batch instead of being rejected or overwriting it.
   */
  enqueue(
    kind: FilerTransferState["kind"],
    cancellable: boolean,
    jobs: FilerQueueJob[],
    onSettled?: () => void,
  ): boolean {
    if (jobs.length === 0 || !this.canAcceptTransfer(kind)) return false;

    const entries: PendingQueueEntry[] = jobs.map((job) => ({
      itemId: `filer-item-${++nextItemSerial}`,
      job,
    }));
    const newItems: FilerTransferItem[] = entries.map((entry) => ({
      id: entry.itemId,
      name: entry.job.name,
      transferred: 0,
      total: 0,
      status: "queued",
    }));

    if (
      this.queue &&
      this.queue.kind === kind &&
      this.state.transfer?.status === "running"
    ) {
      this.queue.pending.push(...entries);
      if (onSettled) this.queue.callbacks.push(onSettled);
      this.update({
        transfer: {
          ...this.state.transfer,
          items: [...this.state.transfer.items, ...newItems],
        },
      });
      return true;
    }

    this.stopTimer();
    const queue: ActiveQueue = {
      kind,
      cancellable,
      pending: [...entries],
      errors: [],
      completedAny: false,
      callbacks: onSettled ? [onSettled] : [],
    };
    this.queue = queue;
    this.update({ error: null });
    void this.runQueue(queue, newItems);
    return true;
  }

  private async runQueue(
    queue: ActiveQueue,
    initialItems: FilerTransferItem[],
  ) {
    let seeded = false;
    while (queue.pending.length > 0) {
      if (this.queue !== queue || !this.isConnected()) return;
      const next = queue.pending.shift()!;
      const transfer = new FilerTransfer(
        this,
        queue.cancellable ? api.newTransferId() : undefined,
        next.itemId,
      );
      this.current = transfer;
      const baseItems = seeded
        ? (this.state.transfer?.items ?? initialItems)
        : initialItems;
      seeded = true;
      const items = baseItems.map((item) =>
        item.id === next.itemId ? { ...item, status: "running" as const } : item,
      );
      this.update({
        transfer: {
          kind: queue.kind,
          name: next.job.name,
          transferred: 0,
          total: 0,
          bytesPerSecond: 0,
          status: "running",
          cancellable: queue.cancellable,
          items,
        },
      });

      try {
        await next.job.run(transfer);
        if (
          this.queue !== queue ||
          !this.owns(transfer) ||
          transfer.cancelled ||
          !this.isConnected()
        ) {
          return;
        }
        queue.completedAny = true;
        this.finishQueueItem(next.itemId, "complete");
      } catch (err) {
        if (
          this.queue !== queue ||
          !this.owns(transfer) ||
          transfer.cancelled ||
          !this.isConnected()
        ) {
          return;
        }
        const multi = (this.state.transfer?.items.length ?? 0) > 1;
        queue.errors.push(formatQueueError(next.job.name, err, multi));
        this.finishQueueItem(next.itemId, "error", String(err));
      }
    }

    if (this.queue !== queue) return;
    this.queue = null;
    this.current = null;
    const current = this.state.transfer;
    if (!current) return;

    const hasErrors = queue.errors.length > 0;
    const finalStatus: FilerTransferState["status"] = hasErrors
      ? "error"
      : "complete";
    const errorSummary = hasErrors
      ? queue.errors.length === 1
        ? queue.errors[0]
        : `${queue.errors[0]} (+${queue.errors.length - 1} more failed)`
      : undefined;

    const finished: FilerTransferState = {
      ...current,
      status: finalStatus,
      transferred:
        finalStatus === "complete" && current.total > 0
          ? current.total
          : current.transferred,
    };
    const refresh =
      (queue.kind === "upload" || queue.kind === "copy") && queue.completedAny;
    this.update({
      ...(errorSummary === undefined ? {} : { error: errorSummary }),
      ...(refresh ? { refreshVersion: this.state.refreshVersion + 1 } : {}),
      transfer: finished,
    });
    for (const callback of queue.callbacks) callback();
    this.scheduleClear(finished);
  }

  private finishQueueItem(
    itemId: string,
    status: "complete" | "error",
    error?: string,
  ) {
    const current = this.state.transfer;
    if (!current) return;
    const items = current.items.map((item) => {
      if (item.id !== itemId) return item;
      return {
        ...item,
        status,
        transferred:
          status === "complete" && item.total > 0
            ? item.total
            : item.transferred,
        ...(error === undefined ? {} : { error }),
      };
    });
    this.update({ transfer: { ...current, items } });
  }

  removeQueuedItem = (itemId: string) => {
    const activeQueue = this.queue;
    const current = this.state.transfer;
    if (!activeQueue || !current) return;
    const index = activeQueue.pending.findIndex(
      (entry) => entry.itemId === itemId,
    );
    if (index < 0) return;
    activeQueue.pending.splice(index, 1);
    this.update({
      transfer: {
        ...current,
        items: current.items.filter((item) => item.id !== itemId),
      },
    });
  };

  owns(transfer: FilerTransfer) {
    return !this.disposed && this.current === transfer;
  }
  running(transfer: FilerTransfer) {
    return this.owns(transfer) && this.state.transfer?.status === "running";
  }
  progress(
    transfer: FilerTransfer,
    progress: api.TransferProgress,
    bytesPerSecond: number,
  ) {
    if (!this.running(transfer) || !this.state.transfer) return;
    const current = this.state.transfer;
    const items = transfer.itemId
      ? current.items.map((item) =>
          item.id === transfer.itemId
            ? {
                ...item,
                transferred: progress.transferred,
                total: progress.total,
              }
            : item,
        )
      : current.items;
    this.update({
      transfer: { ...current, ...progress, bytesPerSecond, items },
    });
  }
  finish(
    transfer: FilerTransfer,
    status: FilerTransferState["status"],
    error?: string,
  ) {
    if (!this.owns(transfer) || !this.state.transfer) return;
    const current = this.state.transfer;
    const finished: FilerTransferState = {
      ...current,
      status,
      transferred:
        status === "complete" && current.total > 0
          ? current.total
          : current.transferred,
    };
    this.update({
      ...(error === undefined ? {} : { error }),
      transfer: finished,
    });
    this.scheduleClear(finished);
  }
  cancelTransfer = () => {
    const activeQueue = this.queue;
    if (activeQueue) {
      this.queue = null;
      activeQueue.pending.length = 0;
      const activeTransfer = this.current;
      if (activeTransfer && !activeTransfer.cancelled) {
        activeTransfer.cancelled = true;
        if (activeTransfer.started && activeTransfer.transferId) {
          void api.cancelTransfer(activeTransfer.transferId).catch(() => {});
        }
      }
      this.current = null;
      const current = this.state.transfer;
      if (current) {
        const items = current.items.map((item) =>
          item.status === "running" || item.status === "queued"
            ? { ...item, status: "cancelled" as const }
            : item,
        );
        const finished: FilerTransferState = {
          ...current,
          status: "cancelled",
          items,
        };
        const refresh =
          (activeQueue.kind === "upload" || activeQueue.kind === "copy") &&
          activeQueue.completedAny;
        this.update({
          ...(refresh
            ? { refreshVersion: this.state.refreshVersion + 1 }
            : {}),
          transfer: finished,
        });
        this.scheduleClear(finished);
      }
      return;
    }
    this.current?.cancel();
  };

  /** Disconnect/close invalidates every pending callback, even if IPC never returns. */
  clear(dispose = false) {
    this.workSerial += 1;
    if (this.queue) {
      this.queue.pending.length = 0;
      this.queue = null;
    }
    if (this.current && !this.current.cancelled) {
      this.current.cancelled = true;
      if (this.current.started && this.current.transferId) {
        void api.cancelTransfer(this.current.transferId).catch(() => {});
      }
    }
    this.current = null;
    this.stopTimer();
    if (this.state.working || this.state.error || this.state.transfer) {
      this.update({ ...EMPTY, refreshVersion: this.state.refreshVersion });
    }
    this.disposed = dispose;
  }

  private scheduleClear(expected: FilerTransferState) {
    this.stopTimer();
    this.clearTimer = setTimeout(
      () => {
        this.clearTimer = null;
        if (!this.disposed && this.state.transfer === expected) {
          this.update({ transfer: null });
        }
      },
      expected.status === "error" ? 3000 : 1800,
    );
  }
  private stopTimer() {
    if (this.clearTimer !== null) clearTimeout(this.clearTimer);
    this.clearTimer = null;
  }
}

/** Callbacks belong to one transfer, so late output cannot update its replacement. */
export class FilerTransfer {
  cancelled = false;
  started = false;
  private samples = [{ time: performance.now(), transferred: 0 }];

  constructor(
    private activity: FilerActivity,
    readonly transferId?: string,
    readonly itemId?: string,
  ) {}

  /** Marks the IPC copy as started and supplies its cancellation id. */
  start() {
    this.check();
    this.started = true;
    return this.transferId;
  }

  get active() {
    return (
      !this.cancelled &&
      this.activity.owns(this) &&
      this.activity.isConnected()
    );
  }
  check = () => {
    if (!this.active) {
      throw new Error("transfer cancelled");
    }
  };
  progress = (progress: api.TransferProgress) => {
    const now = performance.now();
    const samples = this.samples;
    const latest = samples[samples.length - 1];
    if (progress.transferred < latest.transferred) {
      samples.splice(0, samples.length, {
        time: now,
        transferred: progress.transferred,
      });
    } else if (
      progress.transferred !== latest.transferred ||
      now - latest.time >= 250
    ) {
      samples.push({ time: now, transferred: progress.transferred });
    }
    while (samples.length > 2 && samples[1].time <= now - 1000) samples.shift();
    const elapsedSeconds = (now - samples[0].time) / 1000;
    const rate =
      elapsedSeconds > 0
        ? Math.max(
            0,
            (progress.transferred - samples[0].transferred) / elapsedSeconds,
          )
        : 0;
    this.activity.progress(this, progress, rate);
  };
  complete = () => {
    this.check();
    this.activity.finish(this, "complete");
  };
  fail = (error: unknown) => {
    if (!this.cancelled) this.activity.finish(this, "error", String(error));
  };
  cancel = () => {
    if (this.cancelled || !this.activity.running(this)) return;
    this.cancelled = true;
    if (this.started && this.transferId) {
      void api.cancelTransfer(this.transferId).catch(() => {});
    }
    // Do not wait for a stalled network read before removing the running UI.
    this.activity.finish(this, "cancelled");
  };
}

export const filerActivity = (source: string) => {
  let activity = activities.get(source);
  if (!activity) {
    activity = new FilerActivity(source);
    activities.set(source, activity);
  }
  return activity;
};

export function useFilerActivity(source: string) {
  const activity = filerActivity(source);
  const state = useSyncExternalStore(activity.subscribe, activity.getSnapshot);
  const busy =
    state.working ||
    (state.transfer?.status === "running" && state.transfer.kind !== "sync");
  const canUpload = !state.working && activity.canAcceptTransfer("upload");
  return { activity, ...state, busy, canUpload };
}

// The panel may be hidden or moved to another dock. Its transfers and cleanup
// still belong to the session and must outlive the React component.
useStore.subscribe((state) => {
  const tabs = new Map(state.tabs.map((tab) => [tab.info.id, tab]));
  for (const [source, activity] of activities) {
    if (!source) continue;
    const tab = tabs.get(source);
    if (!tab || tab.state !== "connected") activity.clear(!tab);
    if (!tab) activities.delete(source);
  }
  for (const key of syncs.keys()) {
    const transfer = syncs.get(key)!;
    if (!transfer.active) syncs.delete(key);
  }
});

export const remoteEditActivity = (event: api.RemoteEditEvent) => {
  const connected = useStore
    .getState()
    .tabs.some(
      (tab) => tab.info.id === event.sessionId && tab.state === "connected",
    );
  if (!connected) return;
  const activity = filerActivity(event.sessionId);
  const key = `${event.sessionId}:${event.remotePath}`;
  if (event.status === "uploading") {
    const current = activity.getSnapshot().transfer;
    // An automatic save must not replace the Cancel button of a manual copy.
    if (current?.status === "running" && current.kind !== "sync") return;
    syncs.set(key, activity.beginTransfer("sync", event.name));
  } else {
    const transfer = syncs.get(key);
    syncs.delete(key);
    if (event.status === "synced") {
      if (transfer && activity.owns(transfer)) transfer.complete();
    } else {
      const error = `${event.name}: ${event.message ?? (event.status === "kept" ? "local copy kept" : "sync failed")}`;
      if (transfer && activity.owns(transfer)) transfer.fail(error);
      else activity.setError(error);
    }
  }
};

// Keep receiving completions while the Filer is hidden, too.
void api.onRemoteEditState(remoteEditActivity).catch(() => {});
