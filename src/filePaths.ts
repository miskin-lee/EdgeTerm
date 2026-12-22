import * as api from "./api";

/** Parent directory of a POSIX-style remote path (`/` stays `/`). */
export function remoteParent(path: string): string {
  if (!path || path === "/" || !path.includes("/")) return "/";
  const trimmed = path.replace(/\/+$/, "");
  const slash = trimmed.lastIndexOf("/");
  return slash <= 0 ? "/" : trimmed.slice(0, slash);
}

/** Joins an entry name onto a remote directory without doubling `/`. */
export function joinRemote(base: string, name: string): string {
  const trimmed = base.replace(/\/+$/, "");
  return trimmed === "" ? `/${name}` : `${trimmed}/${name}`;
}

/** Joins an entry name onto a local directory using its native separator. */
export function joinLocal(base: string, name: string): string {
  const separator = base.includes("\\") && !base.includes("/") ? "\\" : "/";
  return `${base.replace(/[\\/]+$/, "")}${separator}${name}`;
}

/** Final path segment of a local file or folder path. */
export function localFileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? "upload.bin";
}

/** Human-readable file size for Filer and FTP/SFTP browser rows and progress. */
export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = units[0];
  for (let index = 1; index < units.length && value >= 1024; index += 1) {
    value /= 1024;
    unit = units[index];
  }
  return `${value >= 10 ? value.toFixed(0) : value.toFixed(1)} ${unit}`;
}

/** Dispatches a single-file or recursive directory download over SFTP/FTP. */
export function downloadRemoteEntry(
  sessionId: string,
  remotePath: string,
  localPath: string,
  isDir: boolean,
  onProgress: (progress: api.TransferProgress) => void,
  transferId?: string,
): Promise<void> {
  return isDir
    ? api.sftpDownloadDirectory(
        sessionId,
        remotePath,
        localPath,
        onProgress,
        transferId,
      )
    : api.sftpDownload(
        sessionId,
        remotePath,
        localPath,
        onProgress,
        transferId,
      );
}

/** Dispatches a single-file or recursive directory upload over SFTP/FTP. */
export function uploadLocalEntry(
  sessionId: string,
  localPath: string,
  remotePath: string,
  isDir: boolean,
  onProgress: (progress: api.TransferProgress) => void,
  transferId?: string,
): Promise<void> {
  return isDir
    ? api.sftpUploadDirectory(
        sessionId,
        localPath,
        remotePath,
        onProgress,
        transferId,
      )
    : api.sftpUpload(sessionId, localPath, remotePath, onProgress, transferId);
}
