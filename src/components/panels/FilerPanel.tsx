import type { PhysicalPosition } from "@tauri-apps/api/dpi";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";

import { revealCwdInFiler } from "../../actions";
import {
  useFilerActivity,
  type FilerTransfer,
  type FilerTransferState as TransferState,
} from "../../filerActivity";
import * as api from "../../api";
import {
  downloadRemoteEntry,
  formatFileSize,
  joinLocal,
  joinRemote,
  localFileName,
  remoteParent,
  uploadLocalEntry,
} from "../../filePaths";
import {
  EMPTY_SELECTION,
  batchCollisions,
  clickMode,
  replacePrompt,
  selectEntry,
  selectForMenu,
  selectedEntries,
  typeToSelect,
  type FileSelection,
  type TypeRun,
} from "../../fileSelection";
import {
  DEFAULT_FILE_SORT,
  FILE_SORT_LABELS,
  defaultFileSort,
  sortFileEntries,
  toggleFileSort,
  type FileSort,
  type FileSortKey,
} from "../../fileSort";
import {
  ask,
  open as openDialog,
  save as saveDialog,
} from "../../nativeDialog";
import { IS_MAC, IS_WINDOWS } from "../../platform";
import { chordLabel } from "../../shortcuts";
import { tabTitle, useActiveTab, useStore } from "../../store";
import {
  formatOctalMode,
  mergePermissionBits,
} from "../../filePermissions";
import { ContextMenu, type MenuItem } from "../ContextMenu";
import { DeleteEntryDialog } from "../DeleteEntryDialog";
import { FileIcon } from "../FileIcon";
import {
  FilePropertiesDialog,
  type FilePropertiesTarget,
} from "../FilePropertiesDialog";
import { Icon } from "../icons";
import type { FileEntry, FileProperties, ThemeMode } from "../../types";

interface MenuState {
  x: number;
  y: number;
  items: MenuItem[];
}

interface PropertiesDialogState extends FilePropertiesTarget {
  source: string;
  remoteId: string | null;
}

/** An entry on its way out of the window; `staging` while its copy downloads. */
interface DragOutState {
  path: string;
  name: string;
  /**
   * True while the copy a Windows / Linux drag needs is still downloading,
   * before the system has the drag; a release then cancels it.
   */
  staging: boolean;
}

/** A press on an entry that has not yet travelled far enough to be a drag. */
interface DragPress {
  pointerId: number;
  x: number;
  y: number;
  entry: FileEntry;
}

/** Pointer travel before a press on an entry turns into a drag out. */
const DRAG_OUT_THRESHOLD = 5;

/**
 * Panel width from which the Size column is shown (issue #107). The column
 * and its gap take 63px, so the default 220px sidebar would leave names only
 * about 30px; narrower than this the size stays in the entry's tooltip.
 */
const SIZE_COLUMN_MIN_WIDTH = 300;

/**
 * Whether a drop on the panel would be uploaded. `reason` carries the message
 * to show when it would not; null means say nothing (this panel's own drag
 * out is passing over the window).
 */
interface DropVerdict {
  accept: boolean;
  reason: string | null;
}

/**
 * Where a drag currently is, in CSS pixels, so it can be compared with the
 * panel's own `getBoundingClientRect()`.
 *
 * Tauri types the position as physical, but only Windows measures it that
 * way: wry reads the client point from `ScreenToClient`. macOS passes
 * AppKit's `draggingLocation` and Linux the widget coordinates of GTK's
 * `drag-motion` straight through, and both of those are already logical
 * points. Dividing them by the device pixel ratio put every drop at half its
 * real position, which on a Retina display is far to the left of the Filer —
 * the panel never saw a drop and nothing was ever uploaded.
 */
const dropPoint = (position: PhysicalPosition): { x: number; y: number } =>
  IS_WINDOWS ? position.toLogical(window.devicePixelRatio) : position;

/** `lastPaths` key for the local file system, which every local tab shares. */
const LOCAL_SOURCE = "";

/**
 * The directory last shown for each source (a remote session id, or
 * `LOCAL_SOURCE`), so switching back to a session returns to where the user
 * was browsing instead of its home (issue #74). Module level so hiding the
 * panel keeps it too; entries for closed sessions are pruned as others are
 * recorded.
 */
const lastPaths = new Map<string, string>();

/** Keep the view order when hiding or redocking the panel, for this run. */
let lastSort = DEFAULT_FILE_SORT;

const rememberPath = (source: string, path: string) => {
  const open = new Set(useStore.getState().tabs.map((tab) => tab.info.id));
  for (const key of lastPaths.keys()) {
    if (key !== LOCAL_SOURCE && !open.has(key)) lastPaths.delete(key);
  }
  lastPaths.set(source, path);
};

export function FilerPanel() {
  const tab = useActiveTab();
  const theme = useStore((s) => s.theme);
  const sshFiles = Boolean(
    tab?.info.kind === "ssh" && tab.info.supportsRemoteFiles,
  );
  const remote = sshFiles && tab?.state === "connected";
  // An SSH session that is still connecting or has dropped shows no files at
  // all. Falling back to the local home made a drop meant for the server copy
  // into this machine instead (issue #71).
  const offline = sshFiles && !remote;
  const offlineReason = offline
    ? tab?.state === "connecting"
      ? "Connecting…"
      : "Session disconnected — reconnect to browse and upload files"
    : null;
  // Null for every session without remote files, so switching between local tabs does not
  // count as a source change and reset where the user was browsing.
  const remoteId = remote ? (tab?.info.id ?? null) : null;
  const filerTarget = useStore((s) => s.filerTarget);
  const revealKey = useStore((s) => chordLabel(s.shortcuts.revealCwd));
  /** The last `filerTarget.token` this panel navigated to. */
  const consumedTarget = useRef(0);
  // Shell and SSH sessions have a working directory to reveal (⌘J); file
  // sessions bring their own pane and serial lines have no shell.
  const canReveal = Boolean(
    tab &&
      (tab.info.kind === "local" || tab.info.kind === "ssh") &&
      tab.state === "connected",
  );

  const [path, setPath] = useState("");
  const [draft, setDraft] = useState("");
  const [listingEntries, setEntries] = useState<FileEntry[]>([]);
  const [sort, setSort] = useState<FileSort>(() => lastSort);
  // Every consumer (rows, range selection, typing and batch actions) sees the
  // same order. Sorting only the rendered rows would act on the wrong items.
  const entries = useMemo(
    () => sortFileEntries(listingEntries, sort),
    [listingEntries, sort],
  );
  const [selection, setSelection] = useState<FileSelection>(EMPTY_SELECTION);
  const source = sshFiles ? tab!.info.id : LOCAL_SOURCE;
  const {
    activity,
    busy,
    canUpload,
    error,
    refreshVersion,
    transfer,
    working,
  } = useFilerActivity(source);
  const { setError, cancelTransfer, removeQueuedItem } = activity;
  const [creating, setCreating] = useState<NewEntryDraft | null>(null);
  const [toolbarMenu, setToolbarMenu] = useState<{
    kind: "upload" | "sort";
    x: number;
    y: number;
  } | null>(null);
  // ContextMenu closes itself on any outside mousedown, so by the time a
  // toolbar button's click fires the menu is already gone; remember which
  // dropdown was open so mouse clicks toggle cleanly without breaking
  // keyboard clicks (which have no preceding mousedown and detail === 0).
  const toolbarMenuWasOpen = useRef<"upload" | "sort" | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [pendingDelete, setPendingDelete] = useState<FileEntry | null>(null);
  const [propertiesDialog, setPropertiesDialog] =
    useState<PropertiesDialogState | null>(null);
  const propertiesToken = useRef(0);
  const [openWithApps, setOpenWithApps] = useState<string[]>(loadOpenWithApps);
  const [dragOver, setDragOver] = useState<DropVerdict | null>(null);
  const [dragOut, setDragOut] = useState<DragOutState | null>(null);
  const [showSize, setShowSize] = useState(false);
  const panelRef = useRef<HTMLDivElement>(null);
  const transferListRef = useRef<HTMLDivElement>(null);
  const activityRef = useRef(activity);
  activityRef.current = activity;
  const remoteIdRef = useRef(remoteId);
  const sourceRef = useRef(source);
  sourceRef.current = source;
  const offlineReasonRef = useRef(offlineReason);
  const pathRef = useRef(path);
  const busyRef = useRef(busy);
  const dropFilesRef = useRef<(paths: string[]) => void>(() => {});
  /** Read from the drop handler, which must not act during our own drag. */
  const dragOutRef = useRef<DragOutState | null>(null);
  /**
   * What the last drag out handed to the system. A drop carrying exactly
   * those paths is that drag coming back over this window, and uploading it
   * would send the copy straight back to where it came from. Matching on the
   * paths rather than on "a drag is in flight" keeps a drag whose end was
   * never reported from blocking every later upload.
   */
  const handedOutPaths = useRef<string[]>([]);
  /** Whether the button that started a drag out is still held down. */
  const pointerHeld = useRef(false);
  const dragPress = useRef<DragPress | null>(null);
  const dragTransfer = useRef<FilerTransfer | null>(null);
  const typeRun = useRef<TypeRun | null>(null);

  remoteIdRef.current = remoteId;
  offlineReasonRef.current = offlineReason;
  pathRef.current = path;
  busyRef.current = busy;

  const closeMenu = useCallback(() => setMenu(null), []);
  const closeToolbarMenu = useCallback(() => setToolbarMenu(null), []);
  const toggleToolbarMenu = (
    kind: "upload" | "sort",
    event: MouseEvent<HTMLButtonElement>,
  ) => {
    if (event.detail > 0 && toolbarMenuWasOpen.current === kind) {
      toolbarMenuWasOpen.current = null;
      return;
    }
    toolbarMenuWasOpen.current = null;
    const rect = event.currentTarget.getBoundingClientRect();
    setToolbarMenu((current) =>
      current?.kind === kind ? null : { kind, x: rect.left, y: rect.bottom + 2 },
    );
  };

  const changeSort = (next: FileSort) => {
    lastSort = next;
    setSort(next);
    typeRun.current = null;
  };

  const sortItems = (): MenuItem[] => [
    { heading: "Sort by" },
    ...(Object.keys(FILE_SORT_LABELS) as FileSortKey[]).map((key) => ({
      label: FILE_SORT_LABELS[key],
      mark: "radio" as const,
      checked: sort.key === key,
      action: () => changeSort(sort.key === key ? sort : defaultFileSort(key)),
    })),
    "separator",
    ...(["ascending", "descending"] as const).map((direction) => ({
      label: direction === "ascending" ? "Ascending" : "Descending",
      mark: "radio" as const,
      checked: sort.direction === direction,
      action: () => changeSort({ ...sort, direction }),
    })),
  ];

  const sortColumn = (key: FileSortKey, className: string) => (
    <button
      className={`filer-sort-column ${className}${sort.key === key ? " is-sorted" : ""}`}
      onClick={() => changeSort(toggleFileSort(sort, key))}
      title={`Sort by ${FILE_SORT_LABELS[key]} (${toggleFileSort(sort, key).direction})`}
      aria-label={`Sort by ${FILE_SORT_LABELS[key]}${sort.key === key ? `, ${sort.direction}` : ""}`}
      aria-pressed={sort.key === key}
    >
      {FILE_SORT_LABELS[key]}
      {sort.key === key && (
        <Icon name={sort.direction === "ascending" ? "arrow-up" : "arrow-down"} />
      )}
    </button>
  );

  /**
   * Lists `target` and shows it. Resolves false if the listing failed; the
   * error is shown unless `quiet`, for a caller that has a fallback.
   */
  const load = useCallback(
    async (target: string, quiet = false): Promise<boolean> => {
      if (
        offline || sourceRef.current !== source || remoteIdRef.current !== remoteId
      ) return false;
      const work = activity.beginWork();
      if (!quiet) setError(null);
      try {
        const listing = remoteId
          ? await api.sftpList(remoteId, target)
          : await api.localList(target);
        // The user switched sessions while this was listing; showing it now
        // would put the previous session's files under the new one.
        if (
          !work.current() || sourceRef.current !== source || remoteIdRef.current !== remoteId
        ) {
          return false;
        }
        setPath(listing.path);
        setDraft(listing.path);
        setEntries(listing.entries);
        setSelection(EMPTY_SELECTION);
        rememberPath(remoteId ?? LOCAL_SOURCE, listing.path);
        return true;
      } catch (e) {
        if (work.current() && !quiet) setError(String(e));
        return false;
      } finally {
        work.finish();
      }
    },
    [remoteId, offline, source, activity],
  );

  /**
   * A reveal request not yet navigated to, if it is for the session this
   * panel is showing. Claimed on return, so the mount-time load below and
   * the effect watching `filerTarget` never both act on one request.
   */
  const claimTarget = (): string | null => {
    const target = useStore.getState().filerTarget;
    if (!target || target.token === consumedTarget.current) return null;
    consumedTarget.current = target.token;
    const tabId = useStore.getState().activeId;
    return target.sessionId === tabId ? target.path : null;
  };

  useEffect(() => {
    if (offline) {
      setPath("");
      setDraft("");
      setEntries([]);
      setSelection(EMPTY_SELECTION);
      setCreating(null);
      setError(null);
      return;
    }
    let cancelled = false;
    (async () => {
      try {
        // Revealing with the panel hidden shows it: start at the requested
        // directory rather than loading home first and racing it.
        const target = claimTarget();
        if (target !== null) {
          await load(target);
          return;
        }
        // Coming back to a session resumes where it was browsed; home only
        // the first time, or when that directory no longer lists.
        const last = lastPaths.get(remoteId ?? LOCAL_SOURCE);
        if (last !== undefined && (await load(last, true))) return;
        if (cancelled) return;
        const home = remoteId
          ? await api.sftpHome(remoteId)
          : await api.localHome();
        if (!cancelled) await load(home);
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [remoteId, offline, load]);

  useEffect(() => {
    const target = claimTarget();
    if (target !== null) void load(target);
  }, [filerTarget, load]);

  // Refreshes the open folder when an upload or local-copy queue settles,
  // even if the Filer was hidden or redocked while the batch was running.
  const seenRefresh = useRef({ source, version: refreshVersion });
  useEffect(() => {
    if (seenRefresh.current.source !== source) {
      seenRefresh.current = { source, version: refreshVersion };
      return;
    }
    if (seenRefresh.current.version === refreshVersion) return;
    seenRefresh.current = { source, version: refreshVersion };
    if (pathRef.current) void load(pathRef.current, true);
  }, [source, refreshVersion, load]);

  useEffect(() => {
    const panel = panelRef.current;
    if (!panel) return;
    const observer = new ResizeObserver(() =>
      setShowSize(panel.clientWidth >= SIZE_COLUMN_MIN_WIDTH),
    );
    observer.observe(panel);
    return () => observer.disconnect();
  }, []);

  const runningItemId =
    transfer?.items.find((item) => item.status === "running")?.id ?? null;
  useEffect(() => {
    if (!runningItemId) return;
    transferListRef.current
      ?.querySelector<HTMLElement>(".filer-transfer-item.is-running")
      ?.scrollIntoView?.({ block: "nearest" });
  }, [runningItemId]);

  const goUp = async () => {
    if (!path) return;
    const parent = remoteId ? remoteParent(path) : await api.localParent(path);
    await load(parent);
  };

  const download = async (entry: FileEntry) => {
    if (!remoteId) return;
    let target: string | null = null;
    if (entry.isDir) {
      // A folder lands inside the chosen directory under its own name, so an
      // existing folder of that name is merged into rather than replaced.
      const parent = await openDialog({
        directory: true,
        multiple: false,
        title: `Save folder “${entry.name}” into…`,
      });
      if (typeof parent === "string") target = joinLocal(parent, entry.name);
    } else {
      target = await saveDialog({ defaultPath: entry.name });
    }
    if (!target) return;
    setError(null);
    const transfer = activity.beginTransfer("download", entry.name, true);
    try {
      transfer.check();
      await downloadRemoteEntry(
        remoteId,
        entry.path,
        target,
        entry.isDir,
        transfer.progress,
        transfer.start(),
      );
      transfer.complete();
    } catch (e) {
      transfer.fail(e);
    }
  };

  /**
   * Downloads several entries into one folder the user picks, each under its
   * own name, one after another (issue #101). The folder dialog never warns
   * about names already there, so the batch is checked first: a clash with a
   * link or with the other kind stops it before anything is sent, and names
   * that would be replaced or merged into are confirmed once for the batch.
   */
  const downloadMany = async (picked: FileEntry[]) => {
    const sessionId = remoteIdRef.current;
    if (!sessionId || picked.length === 0 || busyRef.current) return;
    const parent = await openDialog({
      directory: true,
      multiple: false,
      title: `Download ${picked.length} items into…`,
    });
    if (typeof parent !== "string") return;
    if (remoteIdRef.current !== sessionId || busyRef.current) return;
    setError(null);
    let present: FileEntry[];
    try {
      present = (await api.localList(parent)).entries;
    } catch (e) {
      setError(String(e));
      return;
    }
    // APFS and NTFS match names case-insensitively by default.
    const collisions = batchCollisions(
      picked,
      present,
      "local",
      IS_MAC || IS_WINDOWS,
    );
    if (collisions.blocked) {
      setError(collisions.blocked);
      return;
    }
    if (collisions.existing.length > 0) {
      const prompt = replacePrompt(collisions.existing, "local");
      const confirmed = await ask(prompt.message, {
        title: "Download",
        kind: "warning",
        okLabel: prompt.okLabel,
        cancelLabel: "Cancel",
      });
      if (!confirmed) return;
    }
    if (remoteIdRef.current !== sessionId) return;

    activityRef.current.enqueue(
      "download",
      true,
      picked.map((entry) => {
        const target = joinLocal(parent, entry.name);
        return {
          name: entry.name,
          run: async (activeTransfer) => {
            await downloadRemoteEntry(
              sessionId,
              entry.path,
              target,
              entry.isDir,
              activeTransfer.progress,
              activeTransfer.start(),
            );
          },
        };
      }),
    );
  };

  /** Downloads what is selected: alone through its own dialog, else as a batch. */
  const downloadSelection = (picked: FileEntry[]) => {
    if (picked.length === 1) void download(picked[0]);
    else void downloadMany(picked);
  };

  /**
   * Queues one or more local files or folders to upload sequentially into the
   * folder currently open (issue #133). Additional drops or picker selections
   * while an upload is running append to the active queue so every item's
   * status and progress remain visible.
   */
  const uploadPaths = (localPaths: string[]) => {
    const sessionId = remoteIdRef.current;
    const destination = pathRef.current;
    if (!sessionId || !destination || localPaths.length === 0) return;
    activityRef.current.enqueue(
      "upload",
      true,
      localPaths.map((localPath) => {
        const name = localFileName(localPath);
        return {
          name,
          run: async (activeTransfer) => {
            const isDirectory = await api.localIsDirectory(localPath);
            activeTransfer.check();
            await uploadLocalEntry(
              sessionId,
              localPath,
              joinRemote(destination, name),
              isDirectory,
              activeTransfer.progress,
              activeTransfer.start(),
            );
          },
        };
      }),
    );
  };

  /**
   * Files dropped on a Filer that is showing local files land in the folder
   * on screen, the way dropping on a file manager works: uploading needs a
   * remote session, and this is the local half of the same gesture.
   */
  const copyPaths = (sources: string[]) => {
    const destination = pathRef.current;
    if (
      remoteIdRef.current ||
      offlineReasonRef.current ||
      !destination ||
      destination === api.LOCAL_DRIVES_ROOT ||
      sources.length === 0
    ) {
      return;
    }
    const targetActivity = activityRef.current;
    let skipped = 0;
    targetActivity.enqueue(
      "copy",
      false,
      sources.map((itemPath) => ({
        name: localFileName(itemPath),
        run: async (activeTransfer) => {
          const summary = await api.localCopyInto(
            itemPath,
            destination,
            activeTransfer.progress,
          );
          activeTransfer.check();
          if (summary.files === 0 && summary.skipped > 0) skipped += 1;
        },
      })),
      () => {
        if (skipped > 0) {
          targetActivity.setError(
            skipped === sources.length
              ? "Already in this folder"
              : `${skipped} of ${sources.length} items were already in this folder`,
          );
        }
      },
    );
  };

  dropFilesRef.current = (paths) => {
    if (remoteIdRef.current) uploadPaths(paths);
    else copyPaths(paths);
  };

  const updateDragOut = (next: DragOutState | null) => {
    dragOutRef.current = next;
    setDragOut(next);
  };

  /**
   * Whether files dropped on the panel right now would be uploaded, and what
   * to tell the user when they would not. A refusal without a reason is this
   * panel's own drag passing over the window, which says nothing.
   */
  const dropVerdict = (): DropVerdict => {
    if (dragOutRef.current) return { accept: false, reason: null };
    if (offlineReasonRef.current) {
      return { accept: false, reason: offlineReasonRef.current };
    }
    if (!pathRef.current) {
      return { accept: false, reason: "No folder is open yet" };
    }
    // The Windows drive list is a virtual folder: drives can be opened but
    // nothing can be written next to them.
    if (!remoteIdRef.current && pathRef.current === api.LOCAL_DRIVES_ROOT) {
      return { accept: false, reason: "Open a drive to copy files into" };
    }
    const currentActivity = activityRef.current;
    const kind = remoteIdRef.current ? "upload" : "copy";
    if (
      currentActivity.getSnapshot().working ||
      !currentActivity.canAcceptTransfer(kind)
    ) {
      return {
        accept: false,
        reason: "Busy — wait for the current transfer to finish",
      };
    }
    return { accept: true, reason: null };
  };

  /**
   * Hands local paths to the system, which carries them until the user drops
   * them on a folder, the desktop or another application. The gesture the
   * drag attaches to is the one still in progress, so this runs while the
   * button is down; the callback lands when it is released.
   */
  const handToSystem = async (entry: FileEntry, paths: string[]) => {
    handedOutPaths.current = paths;
    updateDragOut({ path: entry.path, name: entry.name, staging: false });
    try {
      await api.startFileDrag(paths, (outcome) => {
        updateDragOut(null);
        if (outcome.error) {
          setError(`Could not drag ${entry.name}: ${outcome.error}`);
        }
      });
    } catch (e) {
      updateDragOut(null);
      setError(String(e));
    }
  };

  /**
   * macOS: hands the system a promise of `entry` rather than a copy of it.
   * Nothing is downloaded while the drag is in flight; a target that takes
   * the drop (Finder, the desktop, another application) names the path it
   * wants, and `deliverPromised` downloads straight there. A drag that is
   * cancelled or let go inside the window costs nothing.
   */
  const promiseToSystem = async (sessionId: string, entry: FileEntry) => {
    updateDragOut({ path: entry.path, name: entry.name, staging: false });
    try {
      await api.startPromisedFileDrag(entry.name, entry.isDir, (event) => {
        switch (event.kind) {
          case "write":
            void deliverPromised(
              sessionId,
              entry,
              event.token,
              event.destination,
            );
            break;
          case "ended":
            updateDragOut(null);
            break;
          case "failed":
            updateDragOut(null);
            setError(`Could not drag ${entry.name}: ${event.error}`);
            break;
        }
      });
    } catch (e) {
      updateDragOut(null);
      setError(String(e));
    }
  };

  /**
   * Downloads a promised entry to where the drop target asked for it, then
   * settles the promise so the target shows the file (or the reason there
   * is none). The transfer is the ordinary cancellable download; a cancel
   * is reported to the target like any other failure.
   */
  const deliverPromised = async (
    sessionId: string,
    entry: FileEntry,
    token: string,
    destination: string,
  ) => {
    setError(null);
    const transfer = activity.beginTransfer("download", entry.name, true);
    let failure: string | null = null;
    try {
      transfer.check();
      await downloadRemoteEntry(
        sessionId,
        entry.path,
        destination,
        entry.isDir,
        transfer.progress,
        transfer.start(),
      );
      transfer.complete();
    } catch (e) {
      failure = transfer.cancelled
        ? `${entry.name}: download cancelled`
        : String(e);
      transfer.fail(e);
    }
    try {
      await api.finishPromisedFile(token, failure);
    } catch (e) {
      setError(String(e));
    }
  };

  /**
   * Drags `entry` out of the window. A local entry is already a file the
   * system can take. A remote one is promised on macOS (see
   * `promiseToSystem`); Windows and Linux have no way to promise a file the
   * drop target fetches later, so there it is downloaded into the staging
   * folder first, and a large one has to finish while the button is held.
   */
  const beginDragOut = async (entry: FileEntry) => {
    if (busyRef.current || dragOutRef.current || atDrivesRoot) return;
    const sessionId = remoteIdRef.current;
    if (!sessionId) {
      await handToSystem(entry, [entry.path]);
      return;
    }
    if (IS_MAC) {
      await promiseToSystem(sessionId, entry);
      return;
    }

    updateDragOut({ path: entry.path, name: entry.name, staging: true });
    setError(null);
    const transfer = activity.beginTransfer("stage", entry.name, true);
    dragTransfer.current = transfer;
    try {
      const staged = await api.dragStagingPath(entry.name);
      transfer.check();
      await downloadRemoteEntry(
        sessionId,
        entry.path,
        staged,
        entry.isDir,
        transfer.progress,
        transfer.start(),
      );
      transfer.complete();
      if (pointerHeld.current) {
        await handToSystem(entry, [staged]);
      } else {
        // The release cancels a copy still running (see `release`); this is
        // the copy that finished just before the release was seen.
        updateDragOut(null);
        setError(
          `${entry.name} finished copying after the drag ended; drag it again to drop it`,
        );
      }
    } catch (e) {
      updateDragOut(null);
      transfer.fail(e);
    }
  };

  const onEntryPointerDown = (
    entry: FileEntry,
    event: ReactPointerEvent<HTMLDivElement>,
  ) => {
    // A drag carries the one entry a plain press selects; ⌘ / Ctrl / Shift
    // presses only change the selection.
    if (clickMode(event, IS_MAC) !== "replace") return;
    pointerHeld.current = true;
    dragPress.current = {
      pointerId: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      entry,
    };
    // Without the capture a quick flick leaves the row before the threshold
    // is reached and the drag never starts.
    event.currentTarget.setPointerCapture(event.pointerId);
  };

  const onEntryPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const press = dragPress.current;
    if (!press || press.pointerId !== event.pointerId) return;
    if (
      Math.abs(event.clientX - press.x) < DRAG_OUT_THRESHOLD &&
      Math.abs(event.clientY - press.y) < DRAG_OUT_THRESHOLD
    ) {
      return;
    }
    dragPress.current = null;
    // The system drag needs the pointer itself; a capture would keep every
    // event inside the webview.
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    void beginDragOut(press.entry);
  };

  // The release may land anywhere — outside the row, outside the window —
  // and staging needs to know whether the gesture is still alive.
  useEffect(() => {
    const release = () => {
      pointerHeld.current = false;
      dragPress.current = null;
      // A drag that ends while its copy is still downloading was never
      // going to drop anything: an accidental few pixels of travel used to
      // download a whole folder that nobody could stop (#45).
      if (dragOutRef.current?.staging) dragTransfer.current?.cancel();
    };
    // A fresh press means any earlier system drag is long over, whether or
    // not its end was ever reported back.
    const press = () => {
      if (dragOutRef.current) updateDragOut(null);
    };
    window.addEventListener("pointerdown", press, true);
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    return () => {
      window.removeEventListener("pointerdown", press, true);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
    };
  }, []);

  useEffect(() => {
    const unlisten = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "leave") {
        setDragOver(null);
        return;
      }

      const position = dropPoint(payload.position);
      const bounds = panelRef.current?.getBoundingClientRect();
      const isOverPanel = Boolean(
        bounds &&
          position.x >= bounds.left &&
          position.x <= bounds.right &&
          position.y >= bounds.top &&
          position.y <= bounds.bottom,
      );
      if (!isOverPanel) {
        setDragOver(null);
        return;
      }
      const verdict = dropVerdict();

      if (payload.type === "drop") {
        setDragOver(null);
        if (payload.paths.length === 0) return;
        // Our own drag out coming back over the window: dropping it here
        // would upload the copy it was just made from.
        const ours = payload.paths.every((dropped) =>
          handedOutPaths.current.includes(dropped),
        );
        if (ours) return;
        if (verdict.accept) dropFilesRef.current(payload.paths);
        // Never swallow a drop in silence; say why it was not taken.
        else if (verdict.reason) setError(verdict.reason);
        return;
      }

      setDragOver(verdict);
    });
    void unlisten.catch(() => {});
    return () => {
      void unlisten.then((off) => off()).catch(() => {});
    };
  }, []);

  const canDrop = remote
    ? canUpload
    : !offline && !working && activity.canAcceptTransfer("copy");
  useEffect(() => {
    if (!canDrop) setDragOver(null);
  }, [canDrop]);

  const upload = async () => {
    if (!remoteIdRef.current) return;
    const picked = await openDialog({
      multiple: true,
      title: "Select files to upload",
    });
    uploadPaths(pickedPaths(picked));
  };

  const uploadFolder = async () => {
    if (!remoteIdRef.current) return;
    const picked = await openDialog({
      directory: true,
      multiple: true,
      title: "Select folders to upload",
    });
    uploadPaths(pickedPaths(picked));
  };

  const removeEntry = async (entry: FileEntry) => {
    setPendingDelete(null);
    const work = activity.beginWork();
    try {
      if (remoteId) await api.sftpRemove(remoteId, entry.path, entry.isDir);
      else await api.localRemove(entry.path, entry.isDir);
      await load(path);
    } catch (e) {
      if (work.current()) setError(String(e));
    } finally {
      work.finish();
    }
  };

  const copyText = (text: string) => {
    navigator.clipboard.writeText(text).catch((e) => setError(String(e)));
  };

  const closeProperties = useCallback(() => {
    propertiesToken.current += 1;
    setPropertiesDialog(null);
  }, []);

  const fetchProperties = (
    token: number,
    targetSource: string,
    targetRemoteId: string | null,
    targetPath: string,
  ) => {
    const request = targetRemoteId
      ? api.sftpStat(targetRemoteId, targetPath)
      : api.localStat(targetPath);
    void request.then(
      (fresh) => {
        if (propertiesToken.current !== token) return;
        setPropertiesDialog((current) =>
          current &&
          current.source === targetSource &&
          current.properties.path === targetPath
            ? {
                ...current,
                properties: fresh,
                loading: false,
                statError: null,
              }
            : current,
        );
      },
      (err) => {
        if (propertiesToken.current !== token) return;
        setPropertiesDialog((current) =>
          current &&
          current.source === targetSource &&
          current.properties.path === targetPath
            ? {
                ...current,
                loading: false,
                statError:
                  current.properties.permissions === null ? String(err) : null,
              }
            : current,
        );
      },
    );
  };

  const openProperties = (entry: FileEntry) => {
    const token = ++propertiesToken.current;
    const location = remote ? (tab ? tabTitle(tab) : "remote") : "local";
    setPropertiesDialog({
      source,
      remoteId,
      location,
      properties: {
        name: entry.name,
        path: entry.path,
        isDir: entry.isDir,
        isSymlink: entry.isSymlink,
        size: entry.size,
        modified: entry.modified,
        accessed: null,
        permissions: entry.permissions,
        owner: entry.owner,
        group: entry.group,
        linkTarget: null,
      },
      loading: true,
      statError: null,
    });
    fetchProperties(token, source, remoteId, entry.path);
  };

  const openFolderProperties = () => {
    if (!path || atDrivesRoot || offline) return;
    const token = ++propertiesToken.current;
    const location = remote ? (tab ? tabTitle(tab) : "remote") : "local";
    setPropertiesDialog({
      source,
      remoteId,
      location,
      properties: folderPlaceholderProperties(path, Boolean(remoteId)),
      loading: true,
      statError: null,
    });
    fetchProperties(token, source, remoteId, path);
  };

  const applyPermissions = async (mode: number) => {
    if (!propertiesDialog) return;
    const {
      remoteId: targetRemoteId,
      source: targetSource,
      properties,
    } = propertiesDialog;
    if (targetRemoteId) {
      await api.sftpSetPermissions(targetRemoteId, properties.path, mode);
    } else {
      await api.localSetPermissions(properties.path, mode);
    }
    if (sourceRef.current === targetSource) {
      setEntries((current) =>
        current.map((item) =>
          item.path === properties.path
            ? {
                ...item,
                permissions: mergePermissionBits(item.permissions, mode),
              }
            : item,
        ),
      );
    }
    closeProperties();
  };

  /**
   * The local path to hand to an application: the entry itself for local
   * sessions, otherwise a copy downloaded into the temp folder that the
   * backend then watches, sending every save back to the server. Null when
   * the download failed (the error is already shown).
   */
  const localCopyOf = async (entry: FileEntry): Promise<string | null> => {
    if (!remoteId) return entry.path;
    setError(null);
    const transfer = activity.beginTransfer("download", entry.name, true);
    try {
      const target = await api.remoteEditPath(remoteId, entry.path, entry.name);
      transfer.check();
      await api.sftpDownload(
        remoteId,
        entry.path,
        target,
        transfer.progress,
        transfer.start(),
      );
      transfer.check();
      await api.watchRemoteEdit(remoteId, target, entry.path);
      transfer.complete();
      return target;
    } catch (e) {
      transfer.fail(e);
      return null;
    }
  };

  /** Opens a file with the default application, or with `app` when given. */
  const openEntry = async (entry: FileEntry, app?: string) => {
    const target = await localCopyOf(entry);
    if (!target) return;
    try {
      await api.openLocalPath(target, app);
      if (app) setOpenWithApps(rememberOpenWithApp(app));
    } catch (e) {
      setError(String(e));
    }
  };

  /**
   * A double-click does what the entry's own Open action does: enter a folder,
   * or hand a file to its application (a remote one as a watched local copy).
   */
  const activate = (entry: FileEntry) => {
    if (entry.isDir) void load(entry.path);
    else if (!busy) void openEntry(entry);
  };

  /**
   * Lets the user pick the application first. Windows has a system chooser
   * that also knows the registered handlers; elsewhere the application is a
   * file to pick (a macOS `.app` bundle, a program on Linux).
   */
  const openEntryWith = async (entry: FileEntry) => {
    if (IS_WINDOWS) {
      const target = await localCopyOf(entry);
      if (!target) return;
      await api.openWithDialog(target).catch((e) => setError(String(e)));
      return;
    }
    const picked = await openDialog({
      title: `Open “${entry.name}” with…`,
      multiple: false,
      directory: false,
      ...(IS_MAC
        ? {
            defaultPath: "/Applications",
            filters: [{ name: "Applications", extensions: ["app"] }],
          }
        : { defaultPath: "/usr/bin" }),
    });
    if (typeof picked === "string") await openEntry(entry, picked);
  };

  const openMenu = (event: MouseEvent, items: MenuItem[]) => {
    event.preventDefault();
    event.stopPropagation();
    setMenu({ x: event.clientX, y: event.clientY, items });
  };

  const openWithMenu = (entry: FileEntry): MenuItem => {
    const other = {
      label: openWithApps.length > 0 ? "Other…" : "Open With…",
      disabled: busy,
      action: () => void openEntryWith(entry),
    };
    if (openWithApps.length === 0) return { ...other, icon: "link-external" };
    return {
      label: "Open With",
      icon: "link-external",
      children: [
        ...openWithApps.map((app) => ({
          label: appDisplayName(app),
          disabled: busy,
          action: () => void openEntry(entry, app),
        })),
        "separator",
        other,
      ],
    };
  };

  /** Menu for a right click inside a selection of several entries. */
  const selectionMenu = (picked: FileEntry[]): MenuItem[] => [
    ...(remote
      ? [
          {
            label: `Download ${picked.length} Items…`,
            icon: "cloud-download" as const,
            disabled: busy,
            action: () => void downloadMany(picked),
          },
          "separator" as const,
        ]
      : []),
    {
      label: "Copy Paths",
      icon: "copy",
      action: () => copyText(picked.map((entry) => entry.path).join("\n")),
    },
    {
      label: "Copy Names",
      icon: "tag",
      action: () => copyText(picked.map((entry) => entry.name).join("\n")),
    },
  ];

  const entryMenu = (entry: FileEntry): MenuItem[] => [
    entry.isDir
      ? {
          label: "Open",
          icon: "folder-opened",
          action: () => void load(entry.path),
        }
      : {
          label: "Open",
          icon: "go-to-file",
          disabled: busy,
          action: () => void openEntry(entry),
        },
    ...(entry.isDir ? [] : [openWithMenu(entry)]),
    ...(remote
      ? [
          {
            label: "Download…",
            icon: "cloud-download" as const,
            disabled: busy,
            action: () => void download(entry),
          },
        ]
      : []),
    "separator",
    { label: "Copy Path", icon: "copy", action: () => copyText(entry.path) },
    { label: "Copy Name", icon: "tag", action: () => copyText(entry.name) },
    "separator",
    {
      label: "Delete…",
      icon: "trash",
      danger: true,
      disabled: busy || atDrivesRoot,
      action: () => setPendingDelete(entry),
    },
    "separator",
    {
      label: "Properties…",
      icon: "info",
      disabled: atDrivesRoot,
      action: () => openProperties(entry),
    },
  ];

  /** Menu for the empty part of the list: actions on the current folder. */
  const folderMenu = (): MenuItem[] => [
    { label: "Sort by", icon: "sort-precedence", children: sortItems() },
    "separator",
    {
      label: "New File…",
      icon: "new-file",
      disabled: busy || !path || atDrivesRoot,
      action: () => setCreating({ kind: "file", name: "" }),
    },
    {
      label: "New Folder…",
      icon: "new-folder",
      disabled: busy || !path || atDrivesRoot,
      action: () => setCreating({ kind: "folder", name: "" }),
    },
    ...(remote
      ? [
          "separator" as const,
          {
            label: "Upload Files…",
            icon: "cloud-upload" as const,
            disabled: !canUpload || !path,
            action: () => void upload(),
          },
          {
            label: "Upload Folder…",
            icon: "cloud-upload" as const,
            disabled: !canUpload || !path,
            action: () => void uploadFolder(),
          },
        ]
      : []),
    "separator",
    {
      label: "Copy Folder Path",
      icon: "copy",
      disabled: !path || atDrivesRoot,
      action: () => copyText(path),
    },
    {
      label: "Refresh",
      icon: "refresh",
      disabled: busy,
      action: () => void load(path),
    },
    "separator",
    {
      label: "Properties…",
      icon: "info",
      disabled: !path || atDrivesRoot || offline,
      action: () => openFolderProperties(),
    },
  ];

  const commitNewEntry = async () => {
    const draft = creating;
    setCreating(null);
    const name = draft?.name.trim();
    if (!draft || !name || !path || atDrivesRoot) return;
    const label = draft.kind === "folder" ? "folder" : "file";
    if (name === "." || name === ".." || /[\\/]/.test(name)) {
      setError(`"${name}" is not a valid ${label} name`);
      return;
    }
    if (entries.some((entry) => entry.name === name)) {
      setError(`"${name}" already exists in this folder`);
      return;
    }
    try {
      if (remoteId) {
        const target = joinRemote(path, name);
        if (draft.kind === "folder") await api.sftpMkdir(remoteId, target);
        else await api.sftpCreateFile(remoteId, target);
      } else {
        const target = joinLocal(path, name);
        if (draft.kind === "folder") await api.localMkdir(target);
        else await api.localCreateFile(target);
      }
      await load(path);
    } catch (e) {
      setError(String(e));
    }
  };

  const multiTransfer = Boolean(transfer && transfer.items.length > 1);
  const completedItems = transfer
    ? transfer.items.filter((item) => item.status === "complete").length
    : 0;
  const transferPercent = transfer
    ? transfer.status === "complete"
      ? 100
      : transfer.status !== "running" && multiTransfer
        ? Math.round((completedItems / transfer.items.length) * 100)
        : transfer.total > 0
          ? Math.min(
              100,
              Math.round((transfer.transferred / transfer.total) * 100),
            )
          : null
    : null;
  const transferLabel = transfer
    ? TRANSFER_LABELS[transfer.kind][transfer.status]
    : "";
  const transferHeading = transfer
    ? formatTransferHeading(transfer, transferLabel)
    : "";
  const totalBatchBytes =
    multiTransfer && transfer
      ? transfer.items.reduce((sum, item) => sum + item.transferred, 0)
      : 0;

  const remoteTitle = (label: string) =>
    remote ? label : `${label} (connected SSH sessions only)`;
  // The Windows drive list is virtual: drives can be opened but not created,
  // deleted or navigated above.
  const atDrivesRoot = !remoteId && path === api.LOCAL_DRIVES_ROOT;
  const selected = selectedEntries(entries, selection);
  const entryOrder = entries.map((entry) => entry.path);

  /** Typing a name's first letters selects it (issue #108); see `typeToSelect`. */
  const onListKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    // Keys typed into the new entry's name field bubble up through the list.
    if (event.target !== event.currentTarget) return;
    const typed = typeToSelect(
      entries,
      selection,
      typeRun.current,
      event.nativeEvent,
      performance.now(),
    );
    if (!typed) return;
    event.preventDefault();
    typeRun.current = typed.run;
    const entry = entries[typed.index];
    if (!entry) return;
    setSelection(selectEntry(selection, entryOrder, entry.path, "replace"));
    event.currentTarget
      .querySelectorAll(".filer-entry")
      [typed.index]?.scrollIntoView({ block: "nearest" });
  };

  return (
    <div
      ref={panelRef}
      className={`panel filer-panel${dragOver ? (dragOver.accept ? " is-drag-over" : dragOver.reason ? " is-drag-blocked" : "") : ""}`}
      style={{ flex: 1 }}
    >
      <div className="panel-header">
        <div className="panel-title is-filer">
          <Icon name="folder" />
          Filer
          <span className="panel-badge">
            {remote || offline ? tab?.info.protocol : "local"}
          </span>
        </div>
      </div>

      {/* Upload and download stay visible on local sessions, just disabled. */}
      <div className="filer-toolbar" role="toolbar" aria-label="File actions">
        <button
          className="panel-action filer-action"
          onClick={() => setCreating({ kind: "file", name: "" })}
          title="New file"
          aria-label="New file"
          disabled={busy || !path || atDrivesRoot}
        >
          <Icon name="new-file" />
        </button>
        <button
          className="panel-action filer-action"
          onClick={() => setCreating({ kind: "folder", name: "" })}
          title="New folder"
          aria-label="New folder"
          disabled={busy || !path || atDrivesRoot}
        >
          <Icon name="new-folder" />
        </button>
        <button
          className={`panel-action filer-action${toolbarMenu?.kind === "upload" ? " is-open" : ""}`}
          onMouseDown={() => {
            toolbarMenuWasOpen.current =
              toolbarMenu?.kind === "upload" ? "upload" : null;
          }}
          onClick={(event) => toggleToolbarMenu("upload", event)}
          title={remoteTitle("Upload files or folders")}
          aria-label="Upload files or folders"
          aria-haspopup="menu"
          aria-expanded={toolbarMenu?.kind === "upload"}
          disabled={!remote || !canUpload || !path}
        >
          <Icon name="cloud-upload" />
        </button>
        <button
          className="panel-action filer-action"
          onClick={() => downloadSelection(selected)}
          title={remoteTitle(
            selected.length > 1
              ? `Download ${selected.length} items`
              : "Download file or folder",
          )}
          aria-label="Download file or folder"
          disabled={!remote || selected.length === 0 || busy}
        >
          <Icon name="cloud-download" />
        </button>
        <button
          className="panel-action filer-action"
          onClick={() => void load(path)}
          title="Refresh"
          aria-label="Refresh"
          disabled={busy || offline}
        >
          <Icon name="refresh" />
        </button>
        <button
          className={`panel-action filer-action${toolbarMenu?.kind === "sort" ? " is-open" : ""}`}
          onMouseDown={() => {
            toolbarMenuWasOpen.current =
              toolbarMenu?.kind === "sort" ? "sort" : null;
          }}
          onClick={(event) => toggleToolbarMenu("sort", event)}
          title={`Sort by ${FILE_SORT_LABELS[sort.key]} (${sort.direction}); folders first`}
          aria-label="Sort files"
          aria-haspopup="menu"
          aria-expanded={toolbarMenu?.kind === "sort"}
        >
          <Icon name="sort-precedence" />
        </button>
        <button
          className="panel-action filer-action filer-action-danger"
          onClick={() => selected.length === 1 && setPendingDelete(selected[0])}
          title={selected.length > 1 ? "Delete (one item at a time)" : "Delete"}
          aria-label="Delete"
          disabled={selected.length !== 1 || busy || atDrivesRoot}
        >
          <Icon name="trash" />
        </button>
      </div>
      {toolbarMenu && (
        <ContextMenu
          x={toolbarMenu.x}
          y={toolbarMenu.y}
          items={
            toolbarMenu.kind === "upload"
              ? [
                  {
                    label: "Upload files…",
                    icon: "cloud-upload",
                    action: () => void upload(),
                  },
                  {
                    label: "Upload folder…",
                    icon: "cloud-upload",
                    action: () => void uploadFolder(),
                  },
                ]
              : sortItems()
          }
          onClose={closeToolbarMenu}
        />
      )}

      <div className="filer-path">
        <button
          className="panel-action filer-action"
          onClick={goUp}
          title="Parent folder"
          aria-label="Parent folder"
          disabled={busy || !path || atDrivesRoot}
        >
          <Icon name="arrow-up" />
        </button>
        <button
          className="panel-action filer-action"
          onClick={() => tab && void revealCwdInFiler(tab.info.id)}
          title={revealKey ? `Terminal folder (${revealKey})` : "Terminal folder"}
          aria-label="Terminal folder"
          disabled={busy || !canReveal}
        >
          <Icon name="target" />
        </button>
        <input
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") void load(draft);
            if (event.key === "Escape") setDraft(path);
          }}
        />
      </div>

      <div className="filer-columns">
        {sortColumn("name", "filer-col-name")}
        {showSize && sortColumn("size", "filer-col-size")}
        {sortColumn("modified", "filer-col-date")}
      </div>

      <div
        className="panel-body filer-list"
        tabIndex={0}
        onKeyDown={onListKeyDown}
        onContextMenu={(event) => openMenu(event, folderMenu())}
        aria-label={
          remote
            ? `${tab?.info.protocol.toUpperCase()} file list. Drop files or folders here to upload, or drag an entry out of the window to download it.`
            : "Local file list. Drop files or folders here to copy them into this folder, or drag an entry out of the window."
        }
      >
        {offlineReason && !error && (
          <div className="panel-empty">{offlineReason}</div>
        )}
        {error && <div className="panel-empty">{error}</div>}
        {creating !== null && (
          <div className="row filer-new-entry">
            <FilerEntryIcon
              name={creating.name}
              isDir={creating.kind === "folder"}
              theme={theme}
            />
            <input
              autoFocus
              value={creating.name}
              placeholder={
                creating.kind === "folder" ? "New folder name" : "New file name"
              }
              onChange={(event) =>
                setCreating({ ...creating, name: event.target.value })
              }
              onBlur={commitNewEntry}
              onKeyDown={(event) => {
                if (event.key === "Enter") void commitNewEntry();
                if (event.key === "Escape") setCreating(null);
              }}
            />
          </div>
        )}
        {entries.map((entry) => {
          const kind = entryKind(entry);
          return (
            <div
              key={entry.path}
              className={`row filer-entry is-${kind}${selection.paths.includes(entry.path) ? " is-active" : ""}${dragOut?.path === entry.path ? " is-dragging-out" : ""}`}
              onMouseDown={(event) => {
                const mode = clickMode(event, IS_MAC);
                if (mode) {
                  setSelection(
                    selectEntry(selection, entryOrder, entry.path, mode),
                  );
                }
              }}
              onPointerDown={(event) => onEntryPointerDown(entry, event)}
              onPointerMove={onEntryPointerMove}
              onDoubleClick={() => activate(entry)}
              onContextMenu={(event) => {
                const next = selectForMenu(selection, entry.path);
                setSelection(next);
                const targets = selectedEntries(entries, next);
                openMenu(
                  event,
                  targets.length > 1 ? selectionMenu(targets) : entryMenu(entry),
                );
              }}
              title={entryTitle(entry)}
            >
              <FilerEntryIcon
                name={entry.name}
                isDir={entry.isDir}
                theme={theme}
              />
              <span className="row-label">{entry.name}</span>
              {showSize && (
                <span className="filer-col-size row-meta">
                  {formatEntrySize(entry)}
                </span>
              )}
              <span className="filer-col-date row-meta">
                {formatDate(entry.modified)}
              </span>
            </div>
          );
        })}
      </div>

      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menu.items}
          onClose={closeMenu}
        />
      )}
      {pendingDelete && (
        <DeleteEntryDialog
          entry={pendingDelete}
          location={remote ? (tab ? tabTitle(tab) : "remote") : "local"}
          onConfirm={() => void removeEntry(pendingDelete)}
          onCancel={() => setPendingDelete(null)}
        />
      )}
      {propertiesDialog && (
        <FilePropertiesDialog
          key={`${propertiesDialog.source}:${propertiesDialog.properties.path}`}
          target={propertiesDialog}
          theme={theme}
          onApplyPermissions={applyPermissions}
          onClose={closeProperties}
        />
      )}

      <div className={`filer-footer${transfer ? " has-transfer" : ""}`}>
        {transfer ? (
          <div
            className={`filer-transfer is-${transfer.status}`}
            role="progressbar"
            aria-label={transferHeading}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={transferPercent ?? undefined}
            aria-valuetext={
              transfer.total > 0
                ? `${formatFileSize(transfer.transferred)} of ${formatFileSize(transfer.total)} at ${formatFileSize(transfer.bytesPerSecond)} per second`
                : `${formatFileSize(transfer.transferred)} at ${formatFileSize(transfer.bytesPerSecond)} per second`
            }
          >
            <div className="filer-transfer-label">
              <span className="filer-transfer-name" title={transferHeading}>
                {transferHeading}
              </span>
              <span className="filer-transfer-value">
                {transfer.status === "error"
                  ? "Failed"
                  : transfer.status === "cancelled"
                    ? "Cancelled"
                    : transferPercent === null
                      ? formatFileSize(transfer.transferred)
                      : `${transferPercent}%`}
              </span>
              {transfer.status === "running" && transfer.cancellable && (
                <button
                  className="panel-action filer-action filer-transfer-cancel"
                  onClick={cancelTransfer}
                  title={multiTransfer ? "Cancel remaining transfers" : "Cancel"}
                  aria-label={`Cancel: ${transfer.name}`}
                >
                  <Icon name="close" />
                </button>
              )}
            </div>
            <div
              className={`filer-transfer-track${transferPercent === null && transfer.status === "running" ? " is-indeterminate" : ""}`}
            >
              <span
                className="filer-transfer-bar"
                style={
                  transferPercent === null
                    ? undefined
                    : { width: `${transferPercent}%` }
                }
              />
            </div>
            <div className="filer-transfer-meta">
              {multiTransfer && transfer.status !== "running" ? (
                <>
                  <span>{formatFileSize(totalBatchBytes)}</span>
                  <span>
                    {completedItems}/{transfer.items.length} completed
                  </span>
                </>
              ) : (
                <>
                  <span>
                    {formatFileSize(transfer.transferred)}
                    {transfer.total > 0 && ` / ${formatFileSize(transfer.total)}`}
                  </span>
                  <span title="Transfer speed">
                    {formatFileSize(transfer.bytesPerSecond)}/s
                  </span>
                </>
              )}
            </div>
            {multiTransfer && (
              <div
                ref={transferListRef}
                className="filer-transfer-items"
                role="list"
                aria-label="Transfer items"
              >
                {transfer.items.map((item) => {
                  const itemPercent =
                    item.status === "complete"
                      ? 100
                      : item.total > 0
                        ? Math.min(
                            100,
                            Math.round((item.transferred / item.total) * 100),
                          )
                        : null;
                  return (
                    <div
                      key={item.id}
                      role="listitem"
                      className={`filer-transfer-item is-${item.status}`}
                      title={
                        item.error ? `${item.name}\n${item.error}` : item.name
                      }
                    >
                      <span
                        className="filer-transfer-item-state"
                        aria-hidden="true"
                      >
                        {item.status === "complete" ? (
                          <Icon name="check" />
                        ) : item.status === "error" ? (
                          <Icon name="error" />
                        ) : (
                          <span className="filer-transfer-dot" />
                        )}
                      </span>
                      <span className="filer-transfer-item-name">
                        {item.name}
                      </span>
                      <span className="filer-transfer-item-value">
                        {item.status === "queued"
                          ? "Waiting"
                          : item.status === "error"
                            ? "Failed"
                            : item.status === "cancelled"
                              ? "Cancelled"
                              : itemPercent === null
                                ? item.transferred > 0
                                  ? formatFileSize(item.transferred)
                                  : "0%"
                                : `${itemPercent}%`}
                      </span>
                      {item.status === "queued" &&
                        transfer.status === "running" &&
                        transfer.cancellable && (
                          <button
                            className="panel-action filer-action filer-transfer-item-remove"
                            onClick={() => removeQueuedItem(item.id)}
                            title="Remove from queue"
                            aria-label={`Remove ${item.name} from queue`}
                          >
                            <Icon name="close" />
                          </button>
                        )}
                      <span
                        className={`filer-transfer-item-track${item.status === "running" && itemPercent === null ? " is-indeterminate" : ""}`}
                      >
                        <span
                          className="filer-transfer-item-bar"
                          style={
                            item.status === "queued"
                              ? { width: "0%" }
                              : itemPercent === null
                                ? undefined
                                : { width: `${itemPercent}%` }
                          }
                        />
                      </span>
                    </div>
                  );
                })}
              </div>
            )}
            {dragOver?.accept && (
              <div className="filer-drop-hint filer-drop-message">
                {remote
                  ? transfer.status === "running" && transfer.kind === "upload"
                    ? "Drop files or folders to add to upload queue"
                    : "Drop files or folders to upload"
                  : transfer.status === "running" && transfer.kind === "copy"
                    ? "Drop files or folders to add to copy queue"
                    : "Drop files or folders to copy here"}
              </div>
            )}
            {dragOver?.reason && (
              <div className="filer-drop-hint filer-drop-blocked">
                {dragOver.reason}
              </div>
            )}
          </div>
        ) : dragOver?.accept ? (
          <span className="filer-drop-message">
            {remote
              ? "Drop files or folders to upload"
              : "Drop files or folders to copy here"}
          </span>
        ) : dragOver?.reason ? (
          <span className="filer-drop-blocked">{dragOver.reason}</span>
        ) : (
          <>
            <span>
              {formatEntrySummary(entries)}
              {selected.length > 1 && ` · ${selected.length} selected`}
            </span>
            {busy && <span>working…</span>}
          </>
        )}
      </div>
    </div>
  );
}

/** Footer wording per transfer kind and state; see `TransferState`. */
const TRANSFER_LABELS: Record<
  TransferState["kind"],
  Record<TransferState["status"], string>
> = {
  upload: {
    running: "Uploading",
    complete: "Upload complete",
    error: "Upload failed",
    cancelled: "Upload cancelled",
  },
  download: {
    running: "Downloading",
    complete: "Download complete",
    error: "Download failed",
    cancelled: "Download cancelled",
  },
  sync: {
    running: "Syncing",
    complete: "Synced",
    error: "Sync failed",
    cancelled: "Sync cancelled",
  },
  copy: {
    running: "Copying",
    complete: "Copy complete",
    error: "Copy failed",
    cancelled: "Copy cancelled",
  },
  stage: {
    running: "Preparing to drag",
    complete: "Ready to drop",
    error: "Could not prepare the drag",
    cancelled: "Drag cancelled",
  },
};

function formatTransferHeading(
  transfer: TransferState,
  label: string,
): string {
  const total = transfer.items.length;
  if (total <= 1) return `${label}: ${transfer.name}`;
  const done = transfer.items.filter(
    (item) => item.status === "complete",
  ).length;
  if (transfer.status === "running") {
    const running = transfer.items.findIndex(
      (item) => item.status === "running",
    );
    const step = (running >= 0 ? running : done) + 1;
    return `${label} (${step}/${total}): ${transfer.name}`;
  }
  if (transfer.status === "complete") {
    return `${label}: ${total} items`;
  }
  return done > 0
    ? `${label} (${done}/${total} done)`
    : `${label}: ${total} items`;
}

type FilerEntryKind = "directory" | "file" | "symlink";

/** An entry being named inline at the top of the list before it exists. */
type NewEntryDraft = { kind: "file" | "folder"; name: string };

function FilerEntryIcon({
  name,
  isDir,
  theme,
}: {
  name: string;
  isDir: boolean;
  theme: ThemeMode;
}) {
  return (
    <span className="filer-icon">
      <FileIcon name={name} isDir={isDir} theme={theme} />
    </span>
  );
}


/** Applications the user has opened files with, most recent first. */
const OPEN_WITH_KEY = "edgeterm.filerOpenWith";
const OPEN_WITH_LIMIT = 6;

function loadOpenWithApps(): string[] {
  try {
    const parsed: unknown = JSON.parse(
      localStorage.getItem(OPEN_WITH_KEY) ?? "[]",
    );
    return Array.isArray(parsed)
      ? parsed.filter((app): app is string => typeof app === "string")
      : [];
  } catch {
    return [];
  }
}

function rememberOpenWithApp(app: string): string[] {
  const apps = [app, ...loadOpenWithApps().filter((known) => known !== app)];
  const kept = apps.slice(0, OPEN_WITH_LIMIT);
  try {
    localStorage.setItem(OPEN_WITH_KEY, JSON.stringify(kept));
  } catch {
    // Storage full or unavailable: the menu still works for this session.
  }
  return kept;
}

/** `/Applications/Visual Studio Code.app` → `Visual Studio Code`. */
function appDisplayName(app: string): string {
  const base = localFileName(app);
  return base.replace(/\.(app|exe)$/i, "");
}

function pickedPaths(picked: string | string[] | null): string[] {
  if (Array.isArray(picked)) return picked;
  return typeof picked === "string" ? [picked] : [];
}

function entryKind(entry: FileEntry): FilerEntryKind {
  if (entry.isSymlink) return "symlink";
  return entry.isDir ? "directory" : "file";
}

function entryKindLabel(kind: FilerEntryKind): string {
  if (kind === "directory") return "Folder";
  if (kind === "symlink") return "Link";
  return "File";
}

function folderPlaceholderProperties(
  folderPath: string,
  isRemote: boolean,
): FileProperties {
  const name = isRemote
    ? folderPath.replace(/\/+$/, "").split("/").pop() || "/"
    : localFileName(folderPath) || folderPath;
  return {
    name,
    path: folderPath,
    isDir: true,
    isSymlink: false,
    size: 0,
    modified: null,
    accessed: null,
    permissions: null,
    owner: null,
    group: null,
    linkTarget: null,
  };
}

function entryTitle(entry: FileEntry): string {
  const kind = entryKind(entry);
  const attributes = [entryKindLabel(kind)];
  const size = formatEntrySize(entry);
  if (size) attributes.push(size);
  if (entry.permissions !== null) {
    attributes.push(`Mode ${formatOctalMode(entry.permissions)}`);
  }
  if (entry.owner) {
    attributes.push(entry.group ? `${entry.owner}:${entry.group}` : entry.owner);
  }
  return `${entry.path}\n${attributes.join(" · ")}`;
}

/**
 * A file's size, or "" for a folder (its stat size is the directory block)
 * and for a link: SFTP lists the link itself, so its size is the length of
 * the target path, while a local listing follows it to the target.
 */
function formatEntrySize(entry: FileEntry): string {
  return entry.isDir || entry.isSymlink ? "" : formatFileSize(entry.size);
}

function formatEntrySummary(entries: FileEntry[]): string {
  let folders = 0;
  let files = 0;
  let links = 0;
  for (const entry of entries) {
    const kind = entryKind(entry);
    if (kind === "directory") folders += 1;
    else if (kind === "symlink") links += 1;
    else files += 1;
  }

  const parts = [
    folders > 0 ? `${folders} ${folders === 1 ? "folder" : "folders"}` : "",
    files > 0 ? `${files} ${files === 1 ? "file" : "files"}` : "",
    links > 0 ? `${links} ${links === 1 ? "link" : "links"}` : "",
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "0 items";
}

function formatDate(seconds: number | null): string {
  if (!seconds) return "";
  const d = new Date(seconds * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}/${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
}
