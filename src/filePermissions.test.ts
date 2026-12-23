import { describe, expect, it } from "vitest";

import {
  formatOctalMode,
  formatSymbolicMode,
  mergePermissionBits,
  parseOctalMode,
  permissionBits,
  sanitizeOctalInput,
  togglePermissionBit,
} from "./filePermissions";

describe("POSIX file permission helpers", () => {
  it("extracts and merges chmod bits without clobbering S_IFMT type bits", () => {
    expect(permissionBits(0o100755)).toBe(0o755);
    expect(permissionBits(0o042770)).toBe(0o2770);
    expect(mergePermissionBits(0o100644, 0o4755)).toBe(0o104755);
    expect(mergePermissionBits(0o040755, 0o0700)).toBe(0o040700);
    expect(mergePermissionBits(null, 0o0640)).toBe(0o0640);
  });

  it("formats 4-digit octal modes and parses 3- or 4-digit octal input", () => {
    expect(formatOctalMode(0o100644)).toBe("0644");
    expect(formatOctalMode(0o755)).toBe("0755");
    expect(formatOctalMode(0o4755)).toBe("4755");
    expect(formatOctalMode(0)).toBe("0000");

    expect(parseOctalMode("755")).toBe(0o0755);
    expect(parseOctalMode("0640")).toBe(0o0640);
    expect(parseOctalMode("4755")).toBe(0o4755);
    expect(parseOctalMode("000")).toBe(0);
    expect(parseOctalMode("")).toBeNull();
    expect(parseOctalMode("7")).toBeNull();
    expect(parseOctalMode("75")).toBeNull();
    expect(parseOctalMode("0789")).toBeNull();
    expect(parseOctalMode("10755")).toBeNull();
  });

  it("sanitizes typed octal input while letting the field be cleared", () => {
    expect(sanitizeOctalInput("")).toBe("");
    expect(sanitizeOctalInput("7895a5")).toBe("755");
    expect(sanitizeOctalInput("047551")).toBe("0475");
  });

  it("toggles individual rwx and special bits cleanly", () => {
    const withExec = togglePermissionBit(0o0644, 0o100, true);
    expect(withExec).toBe(0o0744);
    const withSticky = togglePermissionBit(withExec, 0o1000, true);
    expect(withSticky).toBe(0o1744);
    expect(togglePermissionBit(withSticky, 0o200, false)).toBe(0o1544);
  });

  it("renders ls-style symbolic strings including setuid, setgid, and sticky bits", () => {
    expect(formatSymbolicMode(0o100644)).toBe("-rw-r--r--");
    expect(formatSymbolicMode(0o755, { isDir: true })).toBe("drwxr-xr-x");
    expect(formatSymbolicMode(0o777, { isSymlink: true })).toBe("lrwxrwxrwx");
    expect(formatSymbolicMode(0o4755)).toBe("-rwsr-xr-x");
    expect(formatSymbolicMode(0o4644)).toBe("-rwSr--r--");
    expect(formatSymbolicMode(0o2750, { isDir: true })).toBe("drwxr-s---");
    expect(formatSymbolicMode(0o2740, { isDir: true })).toBe("drwxr-S---");
    expect(formatSymbolicMode(0o1777, { isDir: true })).toBe("drwxrwxrwt");
    expect(formatSymbolicMode(0o1776, { isDir: true })).toBe("drwxrwxrwT");
  });
});
