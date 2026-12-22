import { useState } from "react";

import { pasteLineCount } from "../terminalPaste";
import { ClipboardPreview, ConfirmDialog } from "./ConfirmDialog";

interface Props {
  /** The clipboard text waiting to go into the terminal. */
  text: string;
  /** Pastes it; `remember` also turns the warning off for good. */
  onConfirm: (remember: boolean) => void;
  onCancel: () => void;
}

/**
 * Confirmation shown before a paste that would submit more than one command
 * (issue #63).
 */
export function PasteWarningDialog({ text, onConfirm, onCancel }: Props) {
  const [remember, setRemember] = useState(false);
  const lines = pasteLineCount(text);

  return (
    <ConfirmDialog
      titleId="paste-warning-title"
      title={`Paste ${lines > 1 ? `${lines} Lines` : "Long Text"}`}
      confirmLabel="Paste"
      confirmHint="paste"
      confirmVariant="is-primary"
      className="paste-warning-dialog"
      onConfirm={() => onConfirm(remember)}
      onCancel={onCancel}
    >
      <span>
        {lines > 1 ? (
          <>
            The clipboard holds <strong>{lines} lines</strong> (
            {text.length.toLocaleString()} characters). Every line after the
            first runs as its own command.
          </>
        ) : (
          <>
            The clipboard holds{" "}
            <strong>{text.length.toLocaleString()} characters</strong> on one
            line.
          </>
        )}
      </span>
      <ClipboardPreview text={text} />
      <label className="paste-warning-remember">
        <input
          type="checkbox"
          checked={remember}
          onChange={(event) => setRemember(event.target.checked)}
        />
        <span>Don’t warn me again</span>
      </label>
    </ConfirmDialog>
  );
}
