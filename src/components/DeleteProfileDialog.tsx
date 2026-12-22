import type { SessionProfile } from "../types";
import { ConfirmDialog } from "./ConfirmDialog";

interface Props {
  profile: SessionProfile;
  /** One-line summary of the connection target, shown under the name. */
  target: string;
  /** Saved Sender commands scoped to this profile alone; they go with it. */
  scopedCommands: number;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * Confirmation shown before a saved session profile is deleted. Everything
 * that belongs to the profile goes with it, so the dialog spells out what
 * that is.
 */
export function DeleteProfileDialog({
  profile,
  target,
  scopedCommands,
  onConfirm,
  onCancel,
}: Props) {
  const commands =
    scopedCommands === 0
      ? ""
      : scopedCommands === 1
        ? " and its 1 saved Sender command"
        : ` and its ${scopedCommands} saved Sender commands`;

  return (
    <ConfirmDialog
      titleId="delete-profile-title"
      title="Delete Session"
      confirmLabel="Delete"
      confirmHint="delete"
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      <span>
        Delete <strong>{profile.name}</strong>?
      </span>
      <span className="confirm-dialog-target">
        {profile.kind} · {target}
      </span>
      <span className="confirm-dialog-hint">
        The saved session, any stored credentials for it{commands} will be
        removed. This cannot be undone.
      </span>
    </ConfirmDialog>
  );
}
