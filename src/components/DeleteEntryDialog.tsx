import type { FileEntry } from "../types";
import { ConfirmDialog } from "./ConfirmDialog";

interface Props {
  entry: FileEntry;
  /** Where the entry lives, shown next to its path: "local" or the session name. */
  location: string;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * Confirmation shown before the Filer deletes a file or folder, whether the
 * request came from the toolbar or the row's context menu.
 */
export function DeleteEntryDialog({
  entry,
  location,
  onConfirm,
  onCancel,
}: Props) {
  const kind = entry.isSymlink ? "link" : entry.isDir ? "folder" : "file";
  const title =
    kind === "folder"
      ? "Delete Folder"
      : kind === "link"
        ? "Delete Link"
        : "Delete File";
  // Both the local and the SFTP backend refuse to remove a folder with
  // anything in it, so say so rather than let the error explain afterwards.
  const hint =
    kind === "folder"
      ? "Only an empty folder can be deleted. This cannot be undone."
      : kind === "link"
        ? "Only the link itself is removed; what it points to is left alone. This cannot be undone."
        : "The file will be removed. This cannot be undone.";

  return (
    <ConfirmDialog
      titleId="delete-entry-title"
      title={title}
      confirmLabel="Delete"
      confirmHint="delete"
      onConfirm={onConfirm}
      onCancel={onCancel}
    >
      <span>
        Delete {kind} <strong>{entry.name}</strong>?
      </span>
      <span className="confirm-dialog-target">
        {location} · {entry.path}
      </span>
      <span className="confirm-dialog-hint">{hint}</span>
    </ConfirmDialog>
  );
}
