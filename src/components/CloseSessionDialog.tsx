import { tabTitle, type Tab } from "../store";
import { ConfirmDialog } from "./ConfirmDialog";

interface Props {
  /** The live tabs about to close: one, or a strip's worth at once. */
  tabs: Tab[];
  onConfirm: () => void;
  onCancel: () => void;
}

/** Names shown before a bulk close is summarised as "… and N more". */
const LISTED_TABS = 6;

/**
 * Confirmation shown before a live session tab is closed, so a stray ⌘W or
 * mis-click on the tab's ✕ cannot drop an open session and its scrollback.
 */
export function CloseSessionDialog({ tabs, onConfirm, onCancel }: Props) {
  const single = tabs.length === 1 ? tabs[0] : null;
  const connecting = tabs.some((tab) => tab.state === "connecting");
  const connected = tabs.some((tab) => tab.state === "connected");
  const hint =
    connecting && connected
      ? "Connected sessions will be disconnected and their terminal output discarded; connection attempts will be cancelled."
      : connecting
        ? tabs.length === 1
          ? "The connection attempt will be cancelled."
          : "The connection attempts will be cancelled."
        : tabs.length === 1
          ? "The session will be disconnected and its terminal output discarded."
          : "The sessions will be disconnected and their terminal output discarded.";
  const listed = tabs.slice(0, LISTED_TABS);

  return (
    <ConfirmDialog
      titleId="close-session-title"
      title={single ? "Close Session" : `Close ${tabs.length} Sessions`}
      confirmLabel="Close"
      confirmHint="close"
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      {single ? (
        <>
          <span>
            Close <strong>{single.info.name}</strong>?
          </span>
          <span className="confirm-dialog-target">
            {single.info.protocol} · {single.info.address}
          </span>
        </>
      ) : (
        <>
          <span>
            Close <strong>{tabs.length} sessions</strong>?
          </span>
          {listed.map((tab) => (
            <span className="confirm-dialog-target" key={tab.info.id}>
              {tabTitle(tab)} · {tab.info.protocol} · {tab.info.address}
            </span>
          ))}
          {tabs.length > listed.length && (
            <span className="confirm-dialog-target">
              … and {tabs.length - listed.length} more
            </span>
          )}
        </>
      )}
      <span className="confirm-dialog-hint">{hint}</span>
    </ConfirmDialog>
  );
}
