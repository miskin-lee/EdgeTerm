import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";
import { exit } from "@tauri-apps/plugin-process";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react";

import {
  acceptHostKey,
  revealCwdInFiler,
  SESSION_CLOSED_NOTICE,
  splitSession,
} from "./actions";
import * as api from "./api";
import { AuthPromptDialog } from "./components/AuthPromptDialog";
import { ClipboardWriteDialog } from "./components/ClipboardWriteDialog";
import { CloseSessionDialog } from "./components/CloseSessionDialog";
import { QuitConfirmDialog } from "./components/QuitConfirmDialog";
import { FontSizeDialog } from "./components/FontSizeDialog";
import { HostKeyDialog } from "./components/HostKeyDialog";
import { MenuBar } from "./components/MenuBar";
import { DockArea, PanelDropOverlay } from "./components/PanelDocks";
import { PasteWarningDialog } from "./components/PasteWarningDialog";
import {
  SearchOverlay,
  type SearchOverlayHandle,
} from "./components/SearchOverlay";
import { ShortcutsDialog } from "./components/ShortcutsDialog";
import { SshConfigImportDialog } from "./components/SshConfigImportDialog";
import { Splitter } from "./components/Splitter";
import { UpdateDialog } from "./components/UpdateDialog";
import { Workspace } from "./components/Workspace";
import { FilerPanel } from "./components/panels/FilerPanel";
import { SenderPanel } from "./components/panels/SenderPanel";
import { SessionPanel } from "./components/panels/SessionPanel";
import { applyFonts, symbolFallbacks } from "./fonts";
import { commandHistory } from "./history";
import type { PanelDock } from "./panelDock";
import { loadDockSizes, saveDockSizes } from "./panelSizes";
import { IS_WINDOWS } from "./platform";
import { matchAppShortcut } from "./shortcuts";
import { type PanelName, tabTitle, useActiveTab, useStore } from "./store";
import {
  allControllers,
  canAutoFocusTerminal,
  getController,
} from "./terminalRegistry";
import { getTmux } from "./tmuxRegistry";
import {
  isFileSession,
  rootSessionId,
  type SessionGroup,
  type SessionProfile,
  type SessionState,
} from "./types";
import { useUpdater } from "./updater";

// The largest dialog in the application, and one nothing shows until the user
// asks for a session, so it is not part of what the window opens with.
const SessionDialog = lazy(() =>
  import("./components/SessionDialog").then((module) => ({
    default: module.SessionDialog,
  })),
);

const REPO_URL = "https://github.com/miskin-lee/EdgeTerm";

const clamp = (value: number, min: number, max: number) =>
  Math.min(max, Math.max(min, value));

const hasLiveSessions = () =>
  useStore
    .getState()
    .tabs.some((tab) => tab.state === "connecting" || tab.state === "connected");

export default function App() {
  const updater = useUpdater();
  const activeId = useStore((s) => s.activeId);
  const panels = useStore((s) => s.panels);
  const panelDocks = useStore((s) => s.panelDocks);
  const togglePanel = useStore((s) => s.togglePanel);
  const loadProfiles = useStore((s) => s.loadProfiles);
  const sshConfigImport = useStore((s) => s.sshConfigImport);
  const setSshConfigImport = useStore((s) => s.setSshConfigImport);
  const panelFontSize = useStore((s) => s.panelFontSize);
  const bufferFontSize = useStore((s) => s.bufferFontSize);
  const terminalScrollback = useStore((s) => s.terminalScrollback);
  const panelFontFamily = useStore((s) => s.panelFontFamily);
  const bufferFontFamily = useStore((s) => s.bufferFontFamily);
  const symbolFontFamilies = useStore((s) => s.symbolFontFamilies);
  const systemMonoFamily = useStore((s) => s.systemMonoFamily);
  const setPanelFontSize = useStore((s) => s.setPanelFontSize);
  const setBufferFontSize = useStore((s) => s.setBufferFontSize);
  const setPanelFontFamily = useStore((s) => s.setPanelFontFamily);
  const setBufferFontFamily = useStore((s) => s.setBufferFontFamily);
  const setTerminalScrollback = useStore((s) => s.setTerminalScrollback);
  const cursorStyle = useStore((s) => s.cursorStyle);
  const cursorBlink = useStore((s) => s.cursorBlink);
  const setCursorStyle = useStore((s) => s.setCursorStyle);
  const setCursorBlink = useStore((s) => s.setCursorBlink);
  const shortcuts = useStore((s) => s.shortcuts);
  const setShortcuts = useStore((s) => s.setShortcuts);
  const setActive = useStore((s) => s.setActive);
  const activateAdjacentTab = useStore((s) => s.activateAdjacentTab);
  const activateAdjacentPane = useStore((s) => s.activateAdjacentPane);
  const closeTab = useStore((s) => s.closeTab);
  const requestCloseTab = useStore((s) => s.requestCloseTab);
  const setClosePrompt = useStore((s) => s.setClosePrompt);
  const applyState = useStore((s) => s.applyState);
  const hostKeyPrompt = useStore((s) => s.hostKeyPrompt);
  const setHostKeyPrompt = useStore((s) => s.setHostKeyPrompt);
  // A connection stops mid-handshake for each round; answer the oldest first.
  const authPrompt = useStore((s) => s.authPrompts[0] ?? null);
  const addAuthPrompt = useStore((s) => s.addAuthPrompt);
  const clearAuthPrompt = useStore((s) => s.clearAuthPrompt);
  const theme = useStore((s) => s.theme);
  const activeTab = useActiveTab();
  const fileMode = activeTab ? isFileSession(activeTab.info.kind) : false;
  const closePrompt = useStore((s) => s.closePrompt);
  const pastePrompt = useStore((s) => s.pastePrompt);
  const setPastePrompt = useStore((s) => s.setPastePrompt);
  const setPasteWarning = useStore((s) => s.setPasteWarning);
  const clipboardPrompt = useStore((s) => s.clipboardPrompt);
  const setClipboardPrompt = useStore((s) => s.setClipboardPrompt);
  const setProgramClipboard = useStore((s) => s.setProgramClipboard);
  const clipboardTab = useStore((s) =>
    clipboardPrompt
      ? s.tabs.find((tab) => tab.info.id === rootSessionId(clipboardPrompt.sessionId))
      : undefined,
  );
  const tabs = useStore((s) => s.tabs);
  const closingTabs = useMemo(
    () =>
      closePrompt
        ? tabs.filter((tab) => closePrompt.includes(tab.info.id))
        : [],
    [closePrompt, tabs],
  );

  const [dialog, setDialog] = useState<{
    profile: SessionProfile | null;
    group?: SessionGroup;
    saveSessionId?: string;
  } | null>(null);
  const [searchOpen, setSearchOpen] = useState(false);
  const searchRef = useRef<SearchOverlayHandle>(null);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [fontSettingsOpen, setFontSettingsOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [quitPromptOpen, setQuitPromptOpen] = useState(false);

  const modalOpen =
    updater.state.phase !== "idle" ||
    dialog !== null ||
    closingTabs.length > 0 ||
    quitPromptOpen ||
    pastePrompt !== null ||
    clipboardPrompt !== null ||
    authPrompt !== null ||
    hostKeyPrompt !== null ||
    sshConfigImport !== null ||
    fontSettingsOpen ||
    shortcutsOpen ||
    aboutOpen;
  const wasModalOpen = useRef(modalOpen);

  // Modal dialogs (such as SSH password prompts) pull focus into their fields
  // and drop it to <body> when they disable on submit or unmount; once the
  // last modal closes, return unclaimed focus to the active terminal (#118).
  useEffect(() => {
    const closed = wasModalOpen.current && !modalOpen;
    wasModalOpen.current = modalOpen;
    if (!closed || !canAutoFocusTerminal()) return;
    const id = useStore.getState().activeId;
    if (id) getController(id)?.focus();
  }, [modalOpen]);

  const [initialSizes] = useState(loadDockSizes);
  const [leftWidth, setLeftWidth] = useState(initialSizes.left);
  const [rightWidth, setRightWidth] = useState(initialSizes.right);
  const [bottomHeight, setBottomHeight] = useState(initialSizes.bottom);
  const [senderExpanded, setSenderExpanded] = useState(false);

  useEffect(() => {
    const timer = window.setTimeout(
      () =>
        saveDockSizes({
          left: leftWidth,
          right: rightWidth,
          bottom: bottomHeight,
        }),
      300,
    );
    return () => window.clearTimeout(timer);
  }, [leftWidth, rightWidth, bottomHeight]);

  // --- backend events -------------------------------------------------------

  useEffect(() => {
    void loadProfiles();
    // Opt-in feature: fetch the history only for users who enabled it.
    if (useStore.getState().suggestionsEnabled) commandHistory.load();
  }, [loadProfiles]);

  // The window is hidden until there is an interface to show, so the
  // application opens on the UI rather than on an empty frame (issue #35).
  // A hidden window never paints, and `requestAnimationFrame` never fires
  // with it. On Windows the native window remains cloaked for two visible
  // frames, giving WebView2 time to replace its solid startup background.
  useEffect(() => {
    void api
      .showMainWindow()
      .then(() => {
        if (IS_WINDOWS) {
          requestAnimationFrame(() => {
            requestAnimationFrame(() => {
              void api.finishMainWindow().catch(() => {});
            });
          });
        }
      })
      .catch(() => {});
  }, []);

  // The Linux terminal stack leads with the face fontconfig calls
  // `monospace` (see `fontStack`, issue #78). Asked right away rather than
  // with the font scan below, so the first session measures its cells in
  // that face; the answer is null on the other platforms.
  useEffect(() => {
    void api
      .systemMonospaceFamily()
      .then((family) => {
        if (family) useStore.getState().setSystemMonoFamily(family);
      })
      .catch(() => {});
  }, []);

  // xterm is loaded with the first session (see `ensureController`), which
  // leaves the start-up bundle small but would make that first session wait
  // for it. Fetch it in the quiet moment after the window is up instead. The
  // same moment reads the installed fonts for the terminal stack's icon
  // fallback (see `symbolFallbacks`); a terminal already open by then just
  // switches stacks when the answer comes.
  useEffect(() => {
    const timer = window.setTimeout(() => {
      void import("./terminal");
      api
        .listSystemFonts()
        .then((fonts) =>
          useStore.getState().setSymbolFontFamilies(symbolFallbacks(fonts)),
        )
        .catch(() => undefined);
    }, 1000);
    return () => window.clearTimeout(timer);
  }, []);

  // Theme is applied in three places: the CSS variable palette keys off the
  // root data-theme attribute, each live terminal owns its own xterm theme
  // object, and the controller passes the theme on to the semantic layer —
  // which lives in the terminal bundle, so the shell never loads it. The
  // backend is told as well, so the next launch opens its window in this
  // theme's background colour; a failed write only costs that.
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    for (const controller of allControllers()) controller.setTheme(theme);
    void api.setStartupTheme(theme).catch(() => {});
  }, [theme]);

  // main.tsx published the stored families before the first paint; keep the
  // two CSS variables in step with later changes. Live terminals get theirs
  // from TerminalPane, which owns the xterm instance.
  useEffect(() => {
    applyFonts(
      bufferFontFamily,
      panelFontFamily,
      symbolFontFamilies,
      systemMonoFamily,
    );
  }, [bufferFontFamily, panelFontFamily, symbolFontFamilies, systemMonoFamily]);

  useEffect(() => {
    const unlisten = api.onSessionOutput(({ id, data }) => {
      const bytes = api.base64ToBytes(data);
      const tmux = getTmux(id);
      if (tmux) tmux.receive(bytes);
      else getController(id)?.write(bytes);
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, []);

  useEffect(() => {
    const unlisten = api.onSessionState(({ id, state, message }) => {
      applyState(id, state as SessionState, message ?? undefined);
      if (state === "closed") {
        getController(id)?.writeText(SESSION_CLOSED_NOTICE);
      }
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [applyState]);

  useEffect(() => {
    const unlisten = api.onAuthPrompt(addAuthPrompt);
    return () => {
      void unlisten.then((off) => off());
    };
  }, [addAuthPrompt]);

  // A tab-close prompt open underneath would race this dialog for
  // Enter/Esc (both listen on window in the capture phase), so drop it.
  const openQuitPrompt = useCallback(() => {
    setClosePrompt(null);
    setQuitPromptOpen(true);
  }, [setClosePrompt]);

  // Closing the window (macOS ✕, the menubar Close button on Windows,
  // Alt+F4) must not silently drop live connections: hold the close and
  // confirm while any tab is still connecting or connected. Without the
  // preventDefault the listener itself destroys the window.
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested((event) => {
      if (!hasLiveSessions()) return;
      event.preventDefault();
      openQuitPrompt();
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [openQuitPrompt]);

  // ⌘Q on macOS bypasses the window close path, so the Rust menu handler
  // forwards it here; with no live sessions just exit.
  useEffect(() => {
    const unlisten = api.onQuitRequested(() => {
      if (hasLiveSessions()) openQuitPrompt();
      else void exit(0);
    });
    return () => {
      void unlisten.then((off) => off());
    };
  }, [openQuitPrompt]);

  // --- actions --------------------------------------------------------------

  const newSession = useCallback(() => setDialog({ profile: null }), []);
  const saveSession = useCallback((id: string) => {
    const tab = useStore.getState().tabs.find((item) => item.info.id === id);
    if (!tab) return;
    setDialog({ profile: tab.profile, saveSessionId: id });
  }, []);

  // Opening the box focuses it via its mount effect; when it is already
  // open that effect does not re-run, so refocus it explicitly.
  const openSearch = useCallback(() => {
    if (fileMode) return;
    if (searchOpen) searchRef.current?.focus();
    else setSearchOpen(true);
  }, [fileMode, searchOpen]);

  // Jump to the next match; with the search box closed this just opens it
  // so the user can type a query.
  const findNext = useCallback(() => {
    if (fileMode) return;
    if (!searchOpen) setSearchOpen(true);
    else searchRef.current?.findNext();
  }, [fileMode, searchOpen]);

  // --- keyboard -------------------------------------------------------------

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // xterm keeps a hidden textarea for input, so "focus is in a text field"
      // has to exclude the terminal itself or every shortcut would be dead
      // exactly where it matters most.
      const target = event.target as HTMLElement | null;
      const inTerminal = Boolean(target?.closest(".xterm"));
      if (!inTerminal && target?.closest("input, textarea, select")) return;

      // The modifier scheme is platform-specific (⌘ on macOS, Alt elsewhere)
      // and lives in shortcuts.ts; only the dispatch happens here.
      const shortcut = matchAppShortcut(event);
      if (!shortcut) return;

      switch (shortcut.kind) {
        case "tabStep":
          event.preventDefault();
          activateAdjacentTab(shortcut.step);
          return;
        case "togglePanel":
          event.preventDefault();
          togglePanel(shortcut.panel);
          return;
        case "newSession":
          event.preventDefault();
          newSession();
          return;
        case "closeSession":
          event.preventDefault();
          if (activeId) requestCloseTab(activeId);
          return;
        case "find":
          event.preventDefault();
          openSearch();
          return;
        case "findNext":
          event.preventDefault();
          findNext();
          return;
        case "clear":
          if (activeId && !fileMode) {
            event.preventDefault();
            getController(activeId)?.clear();
          }
          return;
        case "revealCwd":
          if (activeId && !fileMode) {
            event.preventDefault();
            void revealCwdInFiler(activeId);
          }
          return;
        case "splitPane":
          if (activeId) {
            event.preventDefault();
            void splitSession(activeId, shortcut.side);
          }
          return;
        case "paneStep":
          event.preventDefault();
          activateAdjacentPane(shortcut.step);
          return;
        case "copy":
        case "paste":
        case "selectAll":
          // The terminal's own: its key filter answers them while it has
          // focus (see terminal.ts). Anywhere else the browser keeps its
          // native editing keys, so ⌘C in a text field still copies from it.
          return;
        case "tab": {
          const tab = useStore
            .getState()
            .tabs.find((item) => item.number === shortcut.number);
          if (tab) {
            event.preventDefault();
            setActive(tab.info.id);
          }
          return;
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    activateAdjacentPane,
    activateAdjacentTab,
    activeId,
    findNext,
    fileMode,
    newSession,
    openSearch,
    requestCloseTab,
    setActive,
    togglePanel,
  ]);

  // --- layout ---------------------------------------------------------------

  // Each panel sits in the dock the user put it in (see panelDock.ts);
  // FTP and SFTP tabs bring their own dual-pane file manager, so the Filer
  // stays hidden there.
  const shown = (dock: PanelDock) =>
    panelDocks[dock].filter(
      (panel) => panels[panel] && !(panel === "filer" && fileMode),
    );
  const left = shown("left");
  const right = shown("right");
  const bottom = shown("bottom");
  const senderCanCompact = bottom.length === 1 && bottom[0] === "sender";
  const senderCompact = senderCanCompact && !senderExpanded;
  const renderPanel = (panel: PanelName) =>
    panel === "sessions" ? (
      <SessionPanel
        onNewSession={(group) => setDialog({ profile: null, group })}
        onEditProfile={(profile) => setDialog({ profile })}
      />
    ) : panel === "filer" ? (
      <FilerPanel />
    ) : (
      <SenderPanel
        compact={senderCompact}
        canCompact={senderCanCompact}
        onExpandedChange={setSenderExpanded}
      />
    );

  return (
    <div
      className="app"
      style={
        {
          "--panel-font-size": `${panelFontSize}px`,
          "--buffer-font-size": `${bufferFontSize}px`,
        } as CSSProperties
      }
    >
      <MenuBar
        onNewSession={newSession}
        onFind={openSearch}
        onFindNext={findNext}
        onFontSettings={() => setFontSettingsOpen(true)}
        onKeyboardShortcuts={() => setShortcutsOpen(true)}
        onCheckForUpdates={() => void updater.checkForUpdates()}
        onAbout={() => setAboutOpen(true)}
      />

      <div className="app-body">
        <div className="main">
          {left.length > 0 && (
            <>
              <DockArea
                dock="left"
                panels={left}
                size={leftWidth}
                render={renderPanel}
              />
              <Splitter
                orientation="vertical"
                onResize={(delta) =>
                  setLeftWidth((width) => clamp(width + delta, 150, 720))
                }
              />
            </>
          )}

          <div className="center">
            <Workspace onNewSession={newSession} onSaveSession={saveSession}>
              {searchOpen && (
                <SearchOverlay
                  ref={searchRef}
                  onClose={() => setSearchOpen(false)}
                />
              )}
            </Workspace>
          </div>

          {right.length > 0 && (
            <>
              <Splitter
                orientation="vertical"
                onResize={(delta) =>
                  setRightWidth((width) => clamp(width - delta, 150, 720))
                }
              />
              <DockArea
                dock="right"
                panels={right}
                size={rightWidth}
                render={renderPanel}
              />
            </>
          )}
        </div>

        {bottom.length > 0 && (
          <>
            <Splitter
              orientation="horizontal"
              onResize={(delta) => {
                if (senderCompact) {
                  if (delta < 0) {
                    setSenderExpanded(true);
                    setBottomHeight((height) => clamp(height - delta, 120, 600));
                  }
                } else {
                  setBottomHeight((height) => clamp(height - delta, 80, 600));
                }
              }}
            />
            <DockArea
              dock="bottom"
              panels={bottom}
              size={senderCompact ? 42 : bottomHeight}
              render={renderPanel}
            />
          </>
        )}
        <PanelDropOverlay />
      </div>

      <UpdateDialog
        appVersion={updater.appVersion}
        portable={updater.portable}
        state={updater.state}
        onDismiss={updater.dismiss}
        onInstall={() => void updater.installUpdate()}
        onCheckAgain={() => void updater.checkForUpdates()}
      />

      {dialog && (
        <Suspense fallback={null}>
          <SessionDialog
            initial={dialog.profile}
            initialGroup={dialog.group}
            saveSessionId={dialog.saveSessionId}
            onClose={() => setDialog(null)}
          />
        </Suspense>
      )}

      {closingTabs.length > 0 && (
        <CloseSessionDialog
          tabs={closingTabs}
          onConfirm={() => {
            // Dismiss first so a second Enter cannot re-enter closeTab while
            // the backend close is still in flight.
            setClosePrompt(null);
            for (const tab of closingTabs) void closeTab(tab.info.id);
          }}
          onCancel={() => setClosePrompt(null)}
        />
      )}

      {quitPromptOpen && (
        <QuitConfirmDialog
          onConfirm={() => {
            setQuitPromptOpen(false);
            void exit(0);
          }}
          onCancel={() => setQuitPromptOpen(false)}
        />
      )}

      {pastePrompt && (
        <PasteWarningDialog
          key={pastePrompt.sessionId}
          text={pastePrompt.text}
          onConfirm={(remember) => {
            // Dismiss first: the dialog's own Enter must not reach the
            // terminal that is about to receive the paste.
            setPastePrompt(null);
            if (remember) setPasteWarning(false);
            // The dialog took focus from the terminal; hand it back so typing
            // continues after the pasted lines (issue #73).
            const controller = getController(pastePrompt.sessionId);
            controller?.writePaste(pastePrompt.text);
            controller?.focus();
          }}
          onCancel={() => {
            setPastePrompt(null);
            getController(pastePrompt.sessionId)?.focus();
          }}
        />
      )}

      {clipboardPrompt && (
        <ClipboardWriteDialog
          key={clipboardPrompt.sessionId}
          session={clipboardTab ? tabTitle(clipboardTab) : "a session"}
          text={clipboardPrompt.text}
          onAllow={(always) => {
            const { sessionId, text } = clipboardPrompt;
            setClipboardPrompt(null);
            if (always) setProgramClipboard("allow");
            const controller = getController(sessionId);
            controller?.allowProgramClipboard(text);
            controller?.focus();
          }}
          onDeny={() => {
            setClipboardPrompt(null);
            getController(clipboardPrompt.sessionId)?.focus();
          }}
        />
      )}

      {authPrompt && (
        <AuthPromptDialog
          key={authPrompt.id}
          prompt={authPrompt}
          onDone={() => clearAuthPrompt(authPrompt.id)}
        />
      )}

      {hostKeyPrompt && (
        <HostKeyDialog
          prompt={hostKeyPrompt}
          onAdd={() => acceptHostKey(hostKeyPrompt, "add")}
          onAccept={() => acceptHostKey(hostKeyPrompt, "replace")}
          onCancel={() => setHostKeyPrompt(null)}
        />
      )}

      {sshConfigImport && (
        <SshConfigImportDialog
          key={sshConfigImport.path}
          preview={sshConfigImport}
          onClose={() => setSshConfigImport(null)}
        />
      )}

      {fontSettingsOpen && (
        <FontSizeDialog
          panelFontSize={panelFontSize}
          bufferFontSize={bufferFontSize}
          panelFontFamily={panelFontFamily}
          bufferFontFamily={bufferFontFamily}
          terminalScrollback={terminalScrollback}
          cursorStyle={cursorStyle}
          cursorBlink={cursorBlink}
          onApply={(settings) => {
            setPanelFontSize(settings.panelFontSize);
            setBufferFontSize(settings.bufferFontSize);
            setPanelFontFamily(settings.panelFontFamily);
            setBufferFontFamily(settings.bufferFontFamily);
            setTerminalScrollback(settings.terminalScrollback);
            setCursorStyle(settings.cursorStyle);
            setCursorBlink(settings.cursorBlink);
            setFontSettingsOpen(false);
          }}
          onClose={() => setFontSettingsOpen(false)}
        />
      )}

      {shortcutsOpen && (
        <ShortcutsDialog
          bindings={shortcuts}
          onApply={(bindings) => {
            setShortcuts(bindings);
            setShortcutsOpen(false);
          }}
          onClose={() => setShortcutsOpen(false)}
        />
      )}

      {aboutOpen && (
        <div className="dialog-backdrop" onMouseDown={() => setAboutOpen(false)}>
          <div
            className="dialog"
            style={{ width: 380 }}
            onMouseDown={(event) => event.stopPropagation()}
          >
            <div className="dialog-header">About EdgeTerm</div>
            <div className="dialog-body" style={{ lineHeight: 1.7 }}>
              <strong>
                EdgeTerm{updater.appVersion ? ` ${updater.appVersion}` : ""}
              </strong>
              <span>
                A small, fast terminal, SSH, SFTP, FTP and serial client. The
                installer is tiny, it starts instantly, and it stays out of
                your way.
              </span>
              <span style={{ color: "var(--fg-faint)" }}>
                Made by miskin ·{" "}
                <a
                  className="about-link"
                  href={REPO_URL}
                  onClick={(event) => {
                    event.preventDefault();
                    void openUrl(REPO_URL).catch((error) => {
                      console.error("Failed to open repository:", error);
                    });
                  }}
                >
                  github.com/miskin-lee/EdgeTerm
                </a>
              </span>
            </div>
            <div className="dialog-footer">
              <button className="btn" onClick={() => setAboutOpen(false)}>
                Close
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
