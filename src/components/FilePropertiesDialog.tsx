import { useEffect, useRef, useState } from "react";

import { formatFileSize } from "../filePaths";
import {
  PERMISSION_ROLES,
  SPECIAL_PERMISSION_BITS,
  formatOctalMode,
  formatSymbolicMode,
  parseOctalMode,
  permissionBits,
  sanitizeOctalInput,
  togglePermissionBit,
} from "../filePermissions";
import { useStore } from "../store";
import { canAutoFocusTerminal, getController } from "../terminalRegistry";
import type { FileProperties, ThemeMode } from "../types";
import { endDialogAttention, requestDialogAttention } from "./dialogAttention";
import { FileIcon } from "./FileIcon";
import { Icon } from "./icons";
import { useDialogDrag } from "./useDialogDrag";

export interface FilePropertiesTarget {
  properties: FileProperties;
  /** Where the entry lives, e.g. "local" or the SSH session title. */
  location: string;
  /** True while a fresh stat/lstat round-trip is still fetching attributes. */
  loading?: boolean;
  /** Error reported if a stat round-trip failed when no cached mode existed. */
  statError?: string | null;
}

interface Props {
  target: FilePropertiesTarget;
  theme: ThemeMode;
  /** Applies new `0o7777` permission bits; rejections display inline. */
  onApplyPermissions: (mode: number) => Promise<void>;
  onClose: () => void;
}

/**
 * Displays metadata for a local or remote Filer entry and lets the user edit
 * POSIX permission bits via checkboxes or a 3–4 digit octal mode (issue #109).
 */
export function FilePropertiesDialog({
  target,
  theme,
  onApplyPermissions,
  onClose,
}: Props) {
  const { properties } = target;
  const { dialogRef, handleProps } = useDialogDrag<HTMLFormElement>();
  const closeButtonRef = useRef<HTMLButtonElement>(null);
  const octalInputRef = useRef<HTMLInputElement>(null);

  const baseMode =
    properties.permissions !== null
      ? permissionBits(properties.permissions)
      : null;
  const [mode, setMode] = useState<number>(() => baseMode ?? 0);
  const [octal, setOctal] = useState<string>(() =>
    baseMode !== null ? formatOctalMode(baseMode) : "",
  );
  const [edited, setEdited] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copiedPath, setCopiedPath] = useState(false);

  // Sync fresh stat permissions into the form unless the user has already
  // started editing the checkboxes or octal field.
  useEffect(() => {
    if (!edited && baseMode !== null) {
      setMode(baseMode);
      setOctal(formatOctalMode(baseMode));
    }
  }, [baseMode, edited]);

  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    closeButtonRef.current?.focus();
    return () => {
      if (
        previous &&
        previous.isConnected &&
        previous !== document.body &&
        previous !== document.documentElement
      ) {
        previous.focus();
        return;
      }
      queueMicrotask(() => {
        if (!canAutoFocusTerminal()) return;
        const activeId = useStore.getState().activeId;
        if (activeId) getController(activeId)?.focus();
      });
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (!busy) onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [busy, onClose]);

  const canEditPermissions = baseMode !== null && !properties.isSymlink;
  const parsedOctal = parseOctalMode(octal);
  const effectiveMode = parsedOctal ?? mode;
  const dirty =
    canEditPermissions && (parsedOctal === null || parsedOctal !== baseMode);

  const toggleBit = (bit: number, checked: boolean) => {
    const next = togglePermissionBit(effectiveMode, bit, checked);
    setEdited(true);
    setError(null);
    setMode(next);
    setOctal(formatOctalMode(next));
  };

  const changeOctal = (raw: string) => {
    const sanitized = sanitizeOctalInput(raw);
    setEdited(true);
    setError(null);
    setOctal(sanitized);
    const parsed = parseOctalMode(sanitized);
    if (parsed !== null) setMode(parsed);
  };

  const copyPath = () => {
    navigator.clipboard
      .writeText(properties.path)
      .then(() => setCopiedPath(true))
      .catch((e) => setError(String(e)));
  };

  const submit = async () => {
    if (!canEditPermissions || !dirty || busy) return;
    if (parsedOctal === null) {
      setError("Enter a 3- or 4-digit octal mode (0000–7777).");
      octalInputRef.current?.focus();
      octalInputRef.current?.select();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onApplyPermissions(parsedOctal);
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };

  const typeLabel = properties.isSymlink
    ? "Symbolic link"
    : properties.isDir
      ? "Folder"
      : "File";
  const showSize = !properties.isDir && !properties.isSymlink;
  const activeError = error ?? target.statError ?? null;

  return (
    <div
      className="dialog-backdrop"
      onMouseDown={() => {
        if (busy || dirty) requestDialogAttention(dialogRef.current);
        else onClose();
      }}
    >
      <form
        ref={dialogRef}
        className="dialog session-dialog file-properties-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="file-properties-title"
        onMouseDown={(event) => event.stopPropagation()}
        onAnimationEnd={endDialogAttention}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div
          className="dialog-header session-dialog-header is-drag-handle"
          {...handleProps}
        >
          <span className="file-properties-badge">
            <FileIcon
              name={properties.name}
              isDir={properties.isDir}
              theme={theme}
            />
          </span>
          <div className="session-dialog-heading">
            <div
              className="session-dialog-title file-properties-title"
              id="file-properties-title"
            >
              {properties.name}
            </div>
            <div className="session-dialog-subtitle">
              {target.location} · {typeLabel}
            </div>
          </div>
          <button
            type="button"
            className="panel-action"
            onClick={onClose}
            disabled={busy}
            title="Close"
            aria-label="Close"
          >
            <Icon name="close" />
          </button>
        </div>

        <div className="dialog-body session-dialog-body file-properties-body">
          <div className="session-section">
            <div className="session-section-heading">
              <Icon name="info" />
              General
            </div>
            <dl className="file-properties-facts">
              <dt>Type</dt>
              <dd>{typeLabel}</dd>

              {properties.isSymlink && (
                <>
                  <dt>Target</dt>
                  <dd className="is-mono">
                    {properties.linkTarget ??
                      (target.loading ? "Loading…" : "—")}
                  </dd>
                </>
              )}

              <dt>Path</dt>
              <dd className="file-properties-path-row">
                <span className="is-mono">{properties.path}</span>
                <button
                  type="button"
                  className="panel-action filer-action file-properties-copy"
                  onClick={copyPath}
                  title={copiedPath ? "Copied" : "Copy path"}
                  aria-label="Copy path"
                >
                  <Icon name={copiedPath ? "check" : "copy"} />
                </button>
              </dd>

              {showSize && (
                <>
                  <dt>Size</dt>
                  <dd className="is-mono">
                    {formatDetailedFileSize(properties.size)}
                  </dd>
                </>
              )}

              {(properties.owner !== null || properties.group !== null) && (
                <>
                  {properties.owner !== null && (
                    <>
                      <dt>Owner</dt>
                      <dd className="is-mono">{properties.owner}</dd>
                    </>
                  )}
                  {properties.group !== null && (
                    <>
                      <dt>Group</dt>
                      <dd className="is-mono">{properties.group}</dd>
                    </>
                  )}
                </>
              )}

              {(properties.modified !== null || !target.loading) && (
                <>
                  <dt>Modified</dt>
                  <dd className="is-mono">
                    {formatFullTimestamp(properties.modified)}
                  </dd>
                </>
              )}

              {(properties.accessed !== null || target.loading) && (
                <>
                  <dt>Accessed</dt>
                  <dd className="is-mono">
                    {properties.accessed !== null
                      ? formatFullTimestamp(properties.accessed)
                      : "Loading…"}
                  </dd>
                </>
              )}
            </dl>
          </div>

          {baseMode !== null ? (
            <div className="session-section">
              <div className="session-section-heading">
                <Icon name="lock" />
                Permissions
                <code className="chmod-symbolic">
                  {formatSymbolicMode(effectiveMode, properties)} (
                  {formatOctalMode(effectiveMode)})
                </code>
              </div>

              {properties.isSymlink ? (
                <div className="session-note">
                  <Icon name="info" />
                  <span>
                    Symbolic link permissions are fixed on POSIX systems; edit
                    the target entry to change access.
                  </span>
                </div>
              ) : (
                <>
                  <div
                    className="chmod-grid"
                    role="group"
                    aria-label="Permission bits"
                  >
                    <span className="chmod-col-head" />
                    <span className="chmod-col-head">Read</span>
                    <span className="chmod-col-head">Write</span>
                    <span className="chmod-col-head">Execute</span>

                    {PERMISSION_ROLES.map((role) => (
                      <div key={role.key} className="chmod-row">
                        <span className="chmod-role-label">{role.label}</span>
                        {(
                          [
                            ["read", "Read", role.read],
                            ["write", "Write", role.write],
                            ["execute", "Execute", role.execute],
                          ] as const
                        ).map(([permKey, permLabel, bit]) => (
                          <label key={permKey} className="chmod-cell">
                            <input
                              type="checkbox"
                              aria-label={`${role.label} ${permLabel.toLowerCase()}`}
                              checked={(effectiveMode & bit) !== 0}
                              disabled={busy}
                              onChange={(event) =>
                                toggleBit(bit, event.target.checked)
                              }
                            />
                          </label>
                        ))}
                      </div>
                    ))}
                  </div>

                  <div
                    className="chmod-special"
                    role="group"
                    aria-label="Special permission bits"
                  >
                    <span className="chmod-role-label">Special</span>
                    <div className="chmod-special-options">
                      {SPECIAL_PERMISSION_BITS.map((special) => (
                        <label key={special.key} className="chmod-special-item">
                          <input
                            type="checkbox"
                            aria-label={special.ariaLabel}
                            checked={(effectiveMode & special.bit) !== 0}
                            disabled={busy}
                            onChange={(event) =>
                              toggleBit(special.bit, event.target.checked)
                            }
                          />
                          <span>{special.label}</span>
                        </label>
                      ))}
                    </div>
                  </div>

                  <div className="chmod-octal-row">
                    <label
                      className="chmod-role-label"
                      htmlFor="file-properties-octal"
                    >
                      Octal
                    </label>
                    <input
                      ref={octalInputRef}
                      id="file-properties-octal"
                      className="chmod-octal-input"
                      type="text"
                      inputMode="numeric"
                      autoCapitalize="none"
                      autoCorrect="off"
                      spellCheck={false}
                      maxLength={4}
                      placeholder={formatOctalMode(baseMode)}
                      value={octal}
                      disabled={busy}
                      aria-label="Octal permissions"
                      onChange={(event) => changeOctal(event.target.value)}
                    />
                    <span className="chmod-octal-hint">
                      <code>chmod {formatOctalMode(effectiveMode)}</code>
                    </span>
                  </div>
                </>
              )}
            </div>
          ) : target.loading ? (
            <div className="session-section">
              <div className="session-section-heading">
                <Icon name="lock" />
                Permissions
                <small>Loading…</small>
              </div>
            </div>
          ) : null}

          {activeError && (
            <div className="dialog-error session-dialog-error" role="alert">
              <Icon name="error" />
              <span>{activeError}</span>
            </div>
          )}
        </div>

        <div className="dialog-footer confirm-dialog-footer">
          {canEditPermissions ? (
            <>
              <span className="confirm-dialog-keys">
                {dirty ? (
                  <>
                    <kbd>Enter</kbd> apply ·{" "}
                  </>
                ) : null}
                <kbd>Esc</kbd> {dirty ? "cancel" : "close"}
              </span>
              <button
                ref={closeButtonRef}
                type="button"
                className="btn"
                onClick={onClose}
                disabled={busy}
              >
                {dirty ? "Cancel" : "Close"}
              </button>
              <button
                type="submit"
                className="btn is-primary"
                disabled={!dirty || busy}
              >
                {busy ? "Applying…" : "Apply"}
              </button>
            </>
          ) : (
            <>
              <span className="confirm-dialog-keys">
                <kbd>Esc</kbd> close
              </span>
              <button
                ref={closeButtonRef}
                type="button"
                className="btn is-primary"
                onClick={onClose}
              >
                Close
              </button>
            </>
          )}
        </div>
      </form>
    </div>
  );
}

function formatDetailedFileSize(bytes: number): string {
  const human = formatFileSize(bytes);
  if (bytes < 1024) return human;
  return `${human} (${bytes.toLocaleString("en-US")} bytes)`;
}

function formatFullTimestamp(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds) || seconds <= 0) return "—";
  const date = new Date(seconds * 1000);
  const pad = (value: number) => String(value).padStart(2, "0");
  return (
    `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ` +
    `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`
  );
}
