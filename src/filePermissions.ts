/**
 * POSIX permission bit helpers for the Filer's Properties and chmod dialog
 * (issue #109). Kept free of UI and xterm dependencies so both components and
 * unit tests can import them without pulling lazy chunks into the entry bundle.
 */

/** Editable permission and special bits (`setuid`, `setgid`, `sticky`, `rwx`). */
export const PERMISSION_MASK = 0o7777;

const FILE_TYPE_MASK = 0o170000;
const S_IFIFO = 0o010000;
const S_IFCHR = 0o020000;
const S_IFDIR = 0o040000;
const S_IFBLK = 0o060000;
const S_IFLNK = 0o120000;
const S_IFSOCK = 0o140000;

export const PERMISSION_ROLES = [
  {
    key: "owner",
    label: "Owner",
    read: 0o400,
    write: 0o200,
    execute: 0o100,
  },
  {
    key: "group",
    label: "Group",
    read: 0o040,
    write: 0o020,
    execute: 0o010,
  },
  {
    key: "others",
    label: "Others",
    read: 0o004,
    write: 0o002,
    execute: 0o001,
  },
] as const;

export const SPECIAL_PERMISSION_BITS = [
  { key: "setuid", label: "Set UID", ariaLabel: "Set UID", bit: 0o4000 },
  { key: "setgid", label: "Set GID", ariaLabel: "Set GID", bit: 0o2000 },
  { key: "sticky", label: "Sticky", ariaLabel: "Sticky bit", bit: 0o1000 },
] as const;

/** Extracts the `0o7777` chmod bits from a full `st_mode` value. */
export function permissionBits(mode: number): number {
  return mode & PERMISSION_MASK;
}

/**
 * Replaces the `0o7777` chmod bits while keeping any `S_IFMT` file-type bits
 * already stored on `previous`.
 */
export function mergePermissionBits(
  previous: number | null,
  mode: number,
): number {
  return ((previous ?? 0) & ~PERMISSION_MASK) | (mode & PERMISSION_MASK);
}

/** Formats a permission mask as a 4-digit octal string (`0644`, `0755`, `4755`). */
export function formatOctalMode(mode: number): string {
  return permissionBits(mode).toString(8).padStart(4, "0");
}

/**
 * Filters a user-typed octal string down to at most four octal digits (`0–7`).
 * An empty string is preserved so clearing the input never snaps back to a
 * default mid-edit.
 */
export function sanitizeOctalInput(raw: string): string {
  return raw.replace(/[^0-7]/g, "").slice(0, 4);
}

/**
 * Parses a 3- or 4-digit octal permission string (`755`, `0755`, `4755`),
 * returning `null` while the field is empty or incomplete.
 */
export function parseOctalMode(text: string): number | null {
  const trimmed = text.trim();
  if (!/^[0-7]{3,4}$/.test(trimmed)) return null;
  return Number.parseInt(trimmed, 8) & PERMISSION_MASK;
}

/** Flips a single permission bit inside the `0o7777` mask. */
export function togglePermissionBit(
  mode: number,
  bit: number,
  enabled: boolean,
): number {
  return enabled
    ? (mode | bit) & PERMISSION_MASK
    : mode & ~bit & PERMISSION_MASK;
}

/**
 * Renders a 10-character `ls -l` mode string such as `-rwxr-xr-x`,
 * `drwxr-sr-x`, or `lrwxrwxrwx`.
 */
export function formatSymbolicMode(
  mode: number,
  kind?: { isDir?: boolean; isSymlink?: boolean },
): string {
  const typeChar = fileTypeSymbol(mode, kind);
  const ownerExec =
    mode & 0o4000 ? (mode & 0o100 ? "s" : "S") : mode & 0o100 ? "x" : "-";
  const groupExec =
    mode & 0o2000 ? (mode & 0o010 ? "s" : "S") : mode & 0o010 ? "x" : "-";
  const otherExec =
    mode & 0o1000 ? (mode & 0o001 ? "t" : "T") : mode & 0o001 ? "x" : "-";

  return (
    typeChar +
    (mode & 0o400 ? "r" : "-") +
    (mode & 0o200 ? "w" : "-") +
    ownerExec +
    (mode & 0o040 ? "r" : "-") +
    (mode & 0o020 ? "w" : "-") +
    groupExec +
    (mode & 0o004 ? "r" : "-") +
    (mode & 0o002 ? "w" : "-") +
    otherExec
  );
}

function fileTypeSymbol(
  mode: number,
  kind?: { isDir?: boolean; isSymlink?: boolean },
): string {
  if (kind?.isSymlink) return "l";
  if (kind?.isDir) return "d";
  switch (mode & FILE_TYPE_MASK) {
    case S_IFLNK:
      return "l";
    case S_IFDIR:
      return "d";
    case S_IFBLK:
      return "b";
    case S_IFCHR:
      return "c";
    case S_IFIFO:
      return "p";
    case S_IFSOCK:
      return "s";
    default:
      return "-";
  }
}
