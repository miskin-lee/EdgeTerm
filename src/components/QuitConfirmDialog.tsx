import { tabTitle, useStore } from "../store";
import { ConfirmDialog } from "./ConfirmDialog";

interface Props {
  onConfirm: () => void;
  onCancel: () => void;
}

const LISTED_SESSIONS = 4;

/**
 * Confirmation shown when the app is asked to quit (window ✕, ⌘Q, Alt+F4)
 * while session tabs are still connecting or connected.
 */
export function QuitConfirmDialog({ onConfirm, onCancel }: Props) {
  const tabs = useStore((s) => s.tabs);
  const live = tabs.filter(
    (tab) => tab.state === "connecting" || tab.state === "connected",
  );
  const shown = live.slice(0, LISTED_SESSIONS);
  const extra = live.length - shown.length;

  return (
    <ConfirmDialog
      titleId="quit-app-title"
      title="Quit EdgeTerm"
      confirmLabel="Quit"
      confirmHint="quit"
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      <span>
        Quit with{" "}
        <strong>
          {live.length} active session{live.length === 1 ? "" : "s"}
        </strong>
        ?
      </span>
      {shown.map((tab) => (
        <span key={tab.info.id} className="confirm-dialog-target">
          {tabTitle(tab)} · {tab.info.protocol}
        </span>
      ))}
      {extra > 0 && (
        <span className="confirm-dialog-target">…and {extra} more</span>
      )}
      <span className="confirm-dialog-hint">
        All connections will be disconnected and their terminal output
        discarded.
      </span>
    </ConfirmDialog>
  );
}
