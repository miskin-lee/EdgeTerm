import { useEffect, useRef, type ReactNode } from "react";

import { pasteLines } from "../terminalPaste";

interface ConfirmDialogProps {
  titleId: string;
  title: ReactNode;
  confirmLabel: string;
  cancelLabel?: string;
  confirmHint: string;
  cancelHint?: string;
  confirmVariant?: "is-danger" | "is-primary";
  className?: string;
  onConfirm: () => void;
  onCancel: () => void;
  children: ReactNode;
}

/**
 * Shared modal shell for Enter-to-confirm / Esc-to-cancel confirmation
 * prompts. Pulls focus out of any active terminal on mount and intercepts
 * Enter and Escape in the capture phase before global shortcut handlers run.
 */
export function ConfirmDialog({
  titleId,
  title,
  confirmLabel,
  cancelLabel = "Cancel",
  confirmHint,
  cancelHint = "cancel",
  confirmVariant = "is-danger",
  className,
  onConfirm,
  onCancel,
  children,
}: ConfirmDialogProps) {
  const confirmRef = useRef<HTMLButtonElement>(null);
  const actionsRef = useRef({ onConfirm, onCancel });
  actionsRef.current = { onConfirm, onCancel };

  useEffect(() => {
    confirmRef.current?.focus();
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Enter") {
        // preventDefault keeps the focused button from also firing a click.
        event.preventDefault();
        event.stopPropagation();
        actionsRef.current.onConfirm();
      } else if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        actionsRef.current.onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  return (
    <div className="dialog-backdrop" onMouseDown={onCancel}>
      <div
        className={`dialog confirm-dialog${className ? ` ${className}` : ""}`}
        role="alertdialog"
        aria-labelledby={titleId}
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="dialog-header" id={titleId}>
          {title}
        </div>
        <div className="dialog-body confirm-dialog-body">{children}</div>
        <div className="dialog-footer confirm-dialog-footer">
          <span className="confirm-dialog-keys">
            <kbd>Enter</kbd> {confirmHint} · <kbd>Esc</kbd> {cancelHint}
          </span>
          <button type="button" className="btn" onClick={onCancel}>
            {cancelLabel}
          </button>
          <button
            ref={confirmRef}
            type="button"
            className={`btn ${confirmVariant}`}
            onClick={onConfirm}
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Lines of clipboard text shown before summarizing the rest. */
const PREVIEW_LINES = 6;
/** Maximum characters per preview line. */
const PREVIEW_COLUMNS = 120;

export function ClipboardPreview({ text }: { text: string }) {
  const preview = pasteLines(text);
  const shown = preview.slice(0, PREVIEW_LINES);

  return (
    <pre className="paste-warning-preview">
      {shown.map((line, index) => (
        <span key={index}>
          {line.length > PREVIEW_COLUMNS
            ? `${line.slice(0, PREVIEW_COLUMNS)}…`
            : line}
          {"\n"}
        </span>
      ))}
      {preview.length > shown.length && (
        <span className="paste-warning-more">
          … and {preview.length - shown.length} more lines
        </span>
      )}
    </pre>
  );
}
