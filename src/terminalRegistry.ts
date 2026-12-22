import type { TerminalController } from "./terminal";
import { deleteTmux, getTmux } from "./tmuxRegistry";

/**
 * Terminal instances outlive the React components that display them, so that
 * switching tabs never destroys scrollback. React only ever borrows the DOM
 * node; this registry owns the lifetime.
 */
const registry = new Map<string, TerminalController>();

export function setController(id: string, controller: TerminalController) {
  registry.set(id, controller);
}

export function getController(id: string): TerminalController | undefined {
  return getTmux(id)?.activeController() ?? registry.get(id);
}

/** The underlying terminal, even when a tmux pane is currently selected. */
export function getBaseController(id: string): TerminalController | undefined {
  return registry.get(id);
}

export function disposeController(id: string) {
  deleteTmux(id);
  registry.get(id)?.dispose();
  registry.delete(id);
}

export function allControllers(): TerminalController[] {
  return [...registry.values()];
}

/**
 * True when no modal dialog is on screen and keyboard focus is not held by
 * another interactive control (a panel filter, Sender's composer, the search
 * box, …), so a newly connected or uncovered terminal may claim focus.
 */
export function canAutoFocusTerminal(): boolean {
  if (typeof document === "undefined") return false;
  if (document.querySelector(".dialog-backdrop")) return false;
  const active = document.activeElement;
  return (
    !active ||
    active === document.body ||
    active === document.documentElement ||
    Boolean(active.closest(".xterm"))
  );
}
