import { useState } from "react";

import { ClipboardPreview, ConfirmDialog } from "./ConfirmDialog";

interface Props {
  /** The session's tab title, so the user knows which program asks. */
  session: string;
  /** What the program wants on the clipboard. */
  text: string;
  /** Writes it; `always` also lets every program do so from now on. */
  onAllow: (always: boolean) => void;
  onDeny: () => void;
}

/**
 * Asked the first time a session's program sets the clipboard with OSC 52
 * (issue #65). Allowing covers the rest of the session.
 */
export function ClipboardWriteDialog({ session, text, onAllow, onDeny }: Props) {
  const [always, setAlways] = useState(false);

  return (
    <ConfirmDialog
      titleId="clipboard-write-title"
      title="Allow Clipboard Access"
      confirmLabel="Allow"
      cancelLabel="Deny"
      confirmHint="allow"
      cancelHint="deny"
      confirmVariant="is-primary"
      className="paste-warning-dialog"
      onConfirm={() => onAllow(always)}
      onCancel={onDeny}
    >
      <span>
        A program in <strong>{session}</strong> wants to copy{" "}
        {text.length.toLocaleString()} characters to the clipboard. Allowing it
        lets this session set the clipboard until it closes.
      </span>
      <ClipboardPreview text={text} />
      <label className="paste-warning-remember">
        <input
          type="checkbox"
          checked={always}
          onChange={(event) => setAlways(event.target.checked)}
        />
        <span>Always allow programs to set the clipboard</span>
      </label>
    </ConfirmDialog>
  );
}
