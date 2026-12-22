import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
} from "react";

import { ensureController, revealCwdInFiler } from "../actions";
import { fontStack } from "../fonts";
import { IS_MAC } from "../platform";
import { chordLabel, type ShortcutCommand } from "../shortcuts";
import { useStore, type Tab } from "../store";
import type { TerminalController } from "../terminal";
import {
  canAutoFocusTerminal,
  getBaseController,
} from "../terminalRegistry";
import { useTmux } from "../useTmux";
import { isFileSession } from "../types";
import { ContextMenu, type MenuItem } from "./ContextMenu";

// The dual-pane file workspace only exists for FTP and SFTP tabs, so it loads
// with the first one instead of with the window.
const FtpPane = lazy(() =>
  import("./FtpPane").then((module) => ({ default: module.FtpPane })),
);
const TmuxWorkspace = lazy(() => import("./TmuxWorkspace"));

interface Props {
  tab: Tab;
  /** Shown in its pane: the tab its strip has selected. */
  visible: boolean;
  /** The active tab of the active pane, which is where keys go. */
  focused: boolean;
  /** Where the pane sits in the workspace; see `Workspace`. */
  style: CSSProperties;
}

/** The user-configurable accelerator for `command`, as a menu writes it. */
export const useAccelerator = (command: ShortcutCommand): string =>
  useStore((s) => chordLabel(s.shortcuts[command]));

export function SessionPane({ tab, visible, focused, style }: Props) {
  const setActive = useStore((s) => s.setActive);
  const id = tab.info.id;
  const { session: tmux, snapshot } = useTmux(id);

  // A press or keyboard focus anywhere in the pane makes its session the
  // active one — menus, the Filer and the Sender follow it — the way a
  // click in a VS Code editor group focuses that group. Capture phase, so
  // xterm's own mousedown handling is untouched.
  const claim = () => {
    if (useStore.getState().activeId !== id) setActive(id);
  };

  return (
    <div
      className={`pane-slot${visible ? "" : " is-hidden"}`}
      style={style}
      onMouseDownCapture={claim}
      onFocusCapture={claim}
    >
      {isFileSession(tab.info.kind) ? (
        <Suspense fallback={null}>
          <FtpPane tab={tab} active={visible} />
        </Suspense>
      ) : (
        <>
          <div className={`terminal-shell${snapshot ? " is-hidden" : ""}`}>
            <TerminalHost
              tab={tab}
              visible={visible && !snapshot}
              focused={focused && !snapshot}
            />
          </div>
          {snapshot && tmux && (
            <Suspense fallback={null}>
              <TmuxWorkspace
                tab={tab}
                session={tmux}
                snapshot={snapshot}
                visible={visible}
                focused={focused}
              />
            </Suspense>
          )}
        </>
      )}
    </div>
  );
}

/** The terminal's right-click menu, with the entries' state when it opened. */
interface TerminalMenu {
  x: number;
  y: number;
  canCopy: boolean;
}

/**
 * Mouse copy / paste, the way terminals conventionally do it: right click
 * follows the `rightClickAction` setting (a context menu, or the Windows
 * console's copy-or-paste on Windows / Linux) and middle click always
 * pastes. Clicks are left alone while a program has enabled mouse
 * reporting, except with Shift held on Windows / Linux, which xterm itself
 * treats as "bypass the program" (macOS has no such key: Option is Meta
 * there).
 */
export function TerminalHost({
  tab,
  visible,
  focused,
  controllerId,
}: {
  tab: Tab;
  visible: boolean;
  focused: boolean;
  controllerId?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const gutterMode = useStore((s) => s.gutterMode);
  const bufferFontSize = useStore((s) => s.bufferFontSize);
  const bufferFontFamily = useStore((s) => s.bufferFontFamily);
  const symbolFontFamilies = useStore((s) => s.symbolFontFamilies);
  const systemMonoFamily = useStore((s) => s.systemMonoFamily);
  const terminalScrollback = useStore((s) => s.terminalScrollback);
  const cursorStyle = useStore((s) => s.cursorStyle);
  const cursorBlink = useStore((s) => s.cursorBlink);
  const suggestionsEnabled = useStore((s) => s.suggestionsEnabled);
  const pasteWarning = useStore((s) => s.pasteWarning);
  const copyOnSelect = useStore((s) => s.copyOnSelect);
  const programClipboard = useStore((s) => s.programClipboard);
  const rightClickAction = useStore((s) => s.rightClickAction);
  const [menu, setMenu] = useState<TerminalMenu | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const id = controllerId ?? tab.info.id;
  // xterm loads on demand, so the terminal can arrive a tick after the pane
  // first renders (see ensureController). Effects that looked it up in the
  // registry right away found nothing and silently did nothing — which cost
  // the active tab its `setVisible(true)`, and with it the WebGL renderer and
  // the semantic colors that ride on it. Keeping it in state re-runs them the
  // moment it exists.
  const [terminal, setTerminal] = useState<TerminalController | null>(null);
  const copyKey = useAccelerator("copy");
  const pasteKey = useAccelerator("paste");
  const selectAllKey = useAccelerator("selectAll");
  const clearKey = useAccelerator("clear");
  const revealCwdKey = useAccelerator("revealCwd");

  const ownsClick = (event: ReactMouseEvent) => {
    const controller = getBaseController(id);
    if (!controller) return null;
    if (controller.isMouseTracked() && (IS_MAC || !event.shiftKey)) {
      return null;
    }
    return controller;
  };

  const onContextMenu = (event: ReactMouseEvent<HTMLDivElement>) => {
    const controller = ownsClick(event);
    if (!controller) return;
    event.preventDefault();
    if (rightClickAction === "copyPaste") {
      // PuTTY: with Copy on Select the selection is on the clipboard
      // already, so the right button only ever pastes — copying it again
      // would take a second right click to paste (issue #66).
      if (copyOnSelect) {
        controller.pasteFromClipboard();
        return;
      }
      // conhost / Windows Terminal: the selection is consumed by the copy.
      if (controller.copySelection()) controller.clearSelection();
      else controller.pasteFromClipboard();
      return;
    }
    setMenu({
      x: event.clientX,
      y: event.clientY,
      canCopy: controller.hasSelection(),
    });
  };

  // Middle click: xterm positions its textarea under the pointer so a
  // browser's native primary-selection paste (Linux) lands in the terminal.
  // That would double up with ours, so both the mouseup and the auxclick
  // default actions are cancelled and the clipboard is pasted explicitly.
  const onMiddleButton = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (event.button !== 1) return;
    const controller = ownsClick(event);
    if (!controller) return;
    event.preventDefault();
    if (event.type === "auxclick") {
      controller.focus();
      controller.pasteFromClipboard();
    }
  };

  // Menu entries run after the menu closed; the terminal takes focus back
  // from the clicked entry so a paste lands in it and typing continues.
  const withTerminal = (fn: (controller: TerminalController) => void) => () => {
    const controller = getBaseController(id);
    if (!controller) return;
    controller.focus();
    fn(controller);
  };

  const menuItems: MenuItem[] = [
    {
      label: "Copy",
      icon: "copy",
      shortcut: copyKey,
      disabled: !menu?.canCopy,
      action: withTerminal((controller) => controller.copySelection()),
    },
    {
      label: "Paste",
      icon: "clippy",
      shortcut: pasteKey,
      action: withTerminal((controller) => controller.pasteFromClipboard()),
    },
    {
      label: "Select All",
      icon: "list-selection",
      shortcut: selectAllKey,
      action: withTerminal((controller) => controller.selectAll()),
    },
    "separator",
    {
      label: "Clear Buffer",
      icon: "clear-all",
      shortcut: clearKey,
      action: withTerminal((controller) => controller.clear()),
    },
    "separator",
    {
      label: "Reveal Working Directory in Filer",
      icon: "folder-opened",
      shortcut: revealCwdKey,
      action: withTerminal(() => void revealCwdInFiler(tab.info.id)),
    },
  ];

  useEffect(() => {
    const element = ref.current;
    if (!element) return;

    const observer = new ResizeObserver(() => {
      getBaseController(id)?.fit();
    });
    observer.observe(element);

    // The terminal already exists by the time a session is open; this only
    // waits when the xterm module is still on its way (see ensureController).
    let live = true;
    void ensureController(id).then((controller) => {
      if (!live) return;
      controller.attach(element);
      const host = element.querySelector(".term-host");
      if (host) observer.observe(host);
      setTerminal(controller);
    });

    return () => {
      live = false;
      observer.disconnect();
    };
  }, [id]);

  useEffect(() => {
    if (!terminal) return;
    terminal.setGutterMode(gutterMode);
    terminal.setFontSize(bufferFontSize);
    terminal.setFontFamily(
      fontStack(
        "mono",
        bufferFontFamily,
        symbolFontFamilies,
        systemMonoFamily,
      ),
    );
    terminal.setScrollback(terminalScrollback);
    terminal.setCursor(cursorStyle, cursorBlink);
    terminal.setSuggestions(suggestionsEnabled);
    terminal.setPasteWarning(pasteWarning);
    terminal.setCopyOnSelect(copyOnSelect);
    terminal.setProgramClipboard(programClipboard);
    terminal.setRightClickAction(rightClickAction);
  }, [
    bufferFontFamily,
    bufferFontSize,
    copyOnSelect,
    cursorBlink,
    cursorStyle,
    gutterMode,
    pasteWarning,
    programClipboard,
    rightClickAction,
    suggestionsEnabled,
    symbolFontFamilies,
    systemMonoFamily,
    terminal,
    terminalScrollback,
  ]);

  useEffect(() => {
    if (!terminal) return;
    // The terminal keeps its WebGL renderer for the tabs shown recently
    // and gives it up for the rest; see TerminalController.setVisible.
    terminal.setVisible(visible);
    if (!visible) return;
    // The pane is hidden while its strip shows another tab, so it can only
    // be measured once it is on screen again.
    const frame = requestAnimationFrame(() => terminal.fit());
    return () => {
      cancelAnimationFrame(frame);
      terminal.setVisible(false);
    };
  }, [visible, terminal]);

  // Keys go to the active tab of the active pane; a tab shown in another
  // pane stays visible without taking them. Never steal focus from a modal
  // dialog (such as an SSH password prompt that opened during handshake).
  useEffect(() => {
    if (!terminal || !focused) return;
    const frame = requestAnimationFrame(() => {
      if (!document.querySelector(".dialog-backdrop")) terminal.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [focused, terminal]);

  // Completing a handshake after a password prompt or reconnect control
  // unmounted leaves focus on <body>; claim it for the newly connected
  // terminal unless another control or modal dialog holds focus (issue #118).
  const prevState = useRef(tab.state);
  useEffect(() => {
    const connected =
      prevState.current !== "connected" && tab.state === "connected";
    prevState.current = tab.state;
    if (!connected || !terminal || !focused) return;
    if (canAutoFocusTerminal()) terminal.focus();
    const frame = requestAnimationFrame(() => {
      if (canAutoFocusTerminal()) terminal.focus();
    });
    return () => cancelAnimationFrame(frame);
  }, [focused, tab.state, terminal]);

  return (
    <>
      <div
        ref={ref}
        className="term-pane"
        onContextMenu={onContextMenu}
        onMouseUp={onMiddleButton}
        onAuxClick={onMiddleButton}
      />
      {menu && (
        <ContextMenu x={menu.x} y={menu.y} items={menuItems} onClose={closeMenu} />
      )}
    </>
  );
}
