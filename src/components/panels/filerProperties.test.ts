import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../platform", () => ({ IS_MAC: true, IS_WINDOWS: false }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async () => () => {},
  }),
}));
vi.mock("../../nativeDialog", () => ({
  open: vi.fn(),
  save: vi.fn(),
  ask: vi.fn().mockResolvedValue(true),
}));
vi.mock("../FileIcon", () => ({ FileIcon: () => null }));
vi.mock("../../api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api")>()),
  sftpHome: vi.fn().mockResolvedValue("/srv"),
  sftpList: vi.fn(),
  sftpStat: vi.fn(),
  sftpSetPermissions: vi.fn().mockResolvedValue(undefined),
  localHome: vi.fn().mockResolvedValue("/Users/ops"),
  localList: vi.fn(),
  localStat: vi.fn(),
  localSetPermissions: vi.fn().mockResolvedValue(undefined),
  onRemoteEditState: vi.fn().mockResolvedValue(() => {}),
}));

import * as api from "../../api";
import { filerActivity } from "../../filerActivity";
import { useStore } from "../../store";
import type { FileEntry, FileProperties } from "../../types";
import { FilerPanel } from "./FilerPanel";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const initialState = useStore.getState();

function makeEntries(base: string): FileEntry[] {
  return [
    {
      name: "releases",
      path: `${base}/releases`,
      isDir: true,
      isSymlink: false,
      size: 4096,
      modified: 1_700_000_000,
      permissions: 0o040755,
      owner: "deploy",
      group: "ops",
    },
    {
      name: "current",
      path: `${base}/current`,
      isDir: false,
      isSymlink: true,
      size: 16,
      modified: 1_700_000_500,
      permissions: 0o120777,
      owner: "deploy",
      group: "ops",
    },
    {
      name: "deploy.sh",
      path: `${base}/deploy.sh`,
      isDir: false,
      isSymlink: false,
      size: 14_532,
      modified: 1_700_001_000,
      permissions: 0o100640,
      owner: "1000",
      group: "1001",
    },
  ];
}

function propsFromEntry(
  entry: FileEntry,
  extra?: Partial<FileProperties>,
): FileProperties {
  return {
    name: entry.name,
    path: entry.path,
    isDir: entry.isDir,
    isSymlink: entry.isSymlink,
    size: entry.size,
    modified: entry.modified,
    accessed: 1_700_002_000,
    permissions: entry.permissions,
    owner: entry.owner,
    group: entry.group,
    linkTarget: entry.isSymlink ? "releases/2026-12" : null,
    ...extra,
  };
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "value",
  )?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("Filer Properties dialog and chmod (#109)", () => {
  let root: Root;
  let container: HTMLDivElement;

  const mount = async () => {
    await act(async () => root.render(createElement(FilerPanel)));
  };

  const rowByName = (name: string) =>
    [...container.querySelectorAll<HTMLElement>(".filer-entry")].find(
      (row) => row.querySelector(".row-label")?.textContent === name,
    )!;

  const openEntryContextMenu = async (name: string) => {
    const row = rowByName(name);
    await act(async () => {
      row.dispatchEvent(
        new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          clientX: 40,
          clientY: 80,
        }),
      );
    });
  };

  const openFolderContextMenu = async () => {
    const list = container.querySelector<HTMLElement>(".filer-list")!;
    await act(async () => {
      list.dispatchEvent(
        new MouseEvent("contextmenu", {
          bubbles: true,
          cancelable: true,
          clientX: 40,
          clientY: 200,
        }),
      );
    });
  };

  const clickMenuItem = async (label: string) => {
    const button = [
      ...container.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    ].find((item) => item.textContent?.includes(label))!;
    expect(button).toBeDefined();
    await act(async () => button.click());
  };

  const dialog = () =>
    container.querySelector<HTMLFormElement>(".file-properties-dialog");

  const factMap = () => {
    const facts = new Map<string, string>();
    const dl = container.querySelector(".file-properties-facts");
    if (!dl) return facts;
    const terms = [...dl.querySelectorAll("dt")];
    const defs = [...dl.querySelectorAll("dd")];
    terms.forEach((dt, index) => {
      facts.set(
        dt.textContent?.trim() ?? "",
        defs[index]?.textContent?.trim() ?? "",
      );
    });
    return facts;
  };

  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
    useStore.setState({ ...initialState }, true);
    filerActivity("").clear();

    const remoteEntries = makeEntries("/srv");
    vi.mocked(api.sftpList).mockImplementation(async (_id, path) => ({
      path,
      entries: remoteEntries,
    }));
    vi.mocked(api.sftpStat).mockImplementation(async (_id, path) => {
      if (path === "/srv") {
        return {
          name: "srv",
          path: "/srv",
          isDir: true,
          isSymlink: false,
          size: 4096,
          modified: 1_700_000_000,
          accessed: 1_700_005_000,
          permissions: 0o040755,
          owner: "0",
          group: "0",
          linkTarget: null,
        };
      }
      const match = remoteEntries.find((entry) => entry.path === path)!;
      return propsFromEntry(match);
    });

    const localEntries = makeEntries("/Users/ops");
    vi.mocked(api.localList).mockImplementation(async (path) => ({
      path,
      entries: localEntries,
    }));
    vi.mocked(api.localStat).mockImplementation(async (path) => {
      const match = localEntries.find((entry) => entry.path === path)!;
      return propsFromEntry(match, { owner: "ops", group: "staff" });
    });

    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    useStore.setState({ ...initialState }, true);
    filerActivity("").clear();
    vi.unstubAllGlobals();
  });

  it("displays SFTP file metadata and applies checkbox chmod changes in place", async () => {
    useStore.getState().addTab(
      {
        id: "ssh-1",
        profileId: "p1",
        name: "prod-web",
        kind: "ssh",
        protocol: "ssh",
        address: "prod.example:22",
        color: null,
        supportsRemoteFiles: true,
      },
      { id: "p1", name: "prod-web", kind: "ssh", host: "prod.example" },
    );
    useStore.getState().setActive("ssh-1");
    await mount();

    await openEntryContextMenu("deploy.sh");
    await clickMenuItem("Properties…");

    expect(api.sftpStat).toHaveBeenCalledExactlyOnceWith(
      "ssh-1",
      "/srv/deploy.sh",
    );
    const facts = factMap();
    expect(facts.get("Type")).toBe("File");
    expect(facts.get("Path")).toBe("/srv/deploy.sh");
    expect(facts.get("Size")).toBe("14 KB (14,532 bytes)");
    expect(facts.get("Owner")).toBe("1000");
    expect(facts.get("Group")).toBe("1001");
    expect(facts.get("Modified")).not.toBe("—");
    expect(facts.get("Accessed")).not.toBe("Loading…");
    expect(
      container.querySelector(".chmod-symbolic")?.textContent,
    ).toBe("-rw-r----- (0640)");

    const ownerExec = container.querySelector<HTMLInputElement>(
      '[aria-label="Owner execute"]',
    )!;
    const othersExec = container.querySelector<HTMLInputElement>(
      '[aria-label="Others execute"]',
    )!;
    const setUid = container.querySelector<HTMLInputElement>(
      '[aria-label="Set UID"]',
    )!;
    const octalInput = container.querySelector<HTMLInputElement>(
      '[aria-label="Octal permissions"]',
    )!;
    expect(octalInput.value).toBe("0640");

    await act(async () => ownerExec.click());
    await act(async () => othersExec.click());
    await act(async () => setUid.click());

    expect(octalInput.value).toBe("4741");
    expect(
      container.querySelector(".chmod-symbolic")?.textContent,
    ).toBe("-rwsr----x (4741)");

    // Unsaved chmod edits flash the dialog rather than discarding changes on a backdrop click.
    await act(async () => {
      container
        .querySelector(".dialog-backdrop")!
        .dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(dialog()).not.toBeNull();
    expect(dialog()?.classList.contains("is-attention")).toBe(true);

    const applyButton = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent === "Apply",
    )!;
    expect(applyButton.disabled).toBe(false);
    await act(async () => applyButton.click());

    expect(api.sftpSetPermissions).toHaveBeenCalledExactlyOnceWith(
      "ssh-1",
      "/srv/deploy.sh",
      0o4741,
    );
    expect(dialog()).toBeNull();
    expect(rowByName("deploy.sh").getAttribute("title")).toContain("Mode 4741");
    expect(rowByName("deploy.sh").classList.contains("is-active")).toBe(true);
  });

  it("syncs 3- and 4-digit octal input with checkboxes on local files and validates incomplete modes", async () => {
    await mount();

    await openEntryContextMenu("deploy.sh");
    await clickMenuItem("Properties…");

    expect(api.localStat).toHaveBeenCalledExactlyOnceWith(
      "/Users/ops/deploy.sh",
    );
    expect(factMap().get("Owner")).toBe("ops");
    expect(factMap().get("Group")).toBe("staff");

    const octalInput = container.querySelector<HTMLInputElement>(
      '[aria-label="Octal permissions"]',
    )!;

    // Clearing the field must stay empty instead of snapping back to 0640.
    await act(async () => setInputValue(octalInput, ""));
    expect(octalInput.value).toBe("");

    await act(async () => setInputValue(octalInput, "75"));
    await act(async () => {
      dialog()!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(api.localSetPermissions).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "3- or 4-digit octal mode",
    );

    await act(async () => setInputValue(octalInput, "755"));
    expect(
      container.querySelector<HTMLInputElement>('[aria-label="Owner execute"]')
        ?.checked,
    ).toBe(true);
    expect(
      container.querySelector<HTMLInputElement>('[aria-label="Group execute"]')
        ?.checked,
    ).toBe(true);
    expect(
      container.querySelector<HTMLInputElement>('[aria-label="Others execute"]')
        ?.checked,
    ).toBe(true);

    await act(async () => {
      dialog()!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(api.localSetPermissions).toHaveBeenCalledExactlyOnceWith(
      "/Users/ops/deploy.sh",
      0o755,
    );
    expect(dialog()).toBeNull();
  });

  it("omits unreliable sizes for folders and symlinks, guards symlinks against chmod, and supports current-folder Properties", async () => {
    useStore.getState().addTab(
      {
        id: "ssh-1",
        profileId: "p1",
        name: "prod-web",
        kind: "ssh",
        protocol: "ssh",
        address: "prod.example:22",
        color: null,
        supportsRemoteFiles: true,
      },
      { id: "p1", name: "prod-web", kind: "ssh", host: "prod.example" },
    );
    useStore.getState().setActive("ssh-1");
    await mount();

    // Symbolic link: displays Target, omits Size, and omits editable chmod controls.
    await openEntryContextMenu("current");
    await clickMenuItem("Properties…");
    let facts = factMap();
    expect(facts.get("Type")).toBe("Symbolic link");
    expect(facts.get("Target")).toBe("releases/2026-12");
    expect(facts.has("Size")).toBe(false);
    expect(
      container.querySelector('[aria-label="Octal permissions"]'),
    ).toBeNull();
    expect(
      [...container.querySelectorAll("button")].some(
        (btn) => btn.textContent === "Apply",
      ),
    ).toBe(false);

    // Clean backdrop click closes read-only dialog immediately.
    await act(async () => {
      container
        .querySelector(".dialog-backdrop")!
        .dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    expect(dialog()).toBeNull();

    // Folder background context menu: opens Properties for the active directory.
    await openFolderContextMenu();
    await clickMenuItem("Properties…");
    expect(api.sftpStat).toHaveBeenCalledWith("ssh-1", "/srv");
    facts = factMap();
    expect(facts.get("Type")).toBe("Folder");
    expect(facts.get("Path")).toBe("/srv");
    expect(facts.has("Size")).toBe(false);
    expect(
      container.querySelector(".chmod-symbolic")?.textContent,
    ).toBe("drwxr-xr-x (0755)");

    // Surface backend chmod rejections inline without closing the dialog.
    vi.mocked(api.sftpSetPermissions).mockRejectedValueOnce(
      new Error("Permission denied"),
    );
    await act(async () =>
      container
        .querySelector<HTMLInputElement>('[aria-label="Group write"]')!
        .click(),
    );
    const applyButton = [...container.querySelectorAll("button")].find(
      (btn) => btn.textContent === "Apply",
    )!;
    await act(async () => applyButton.click());
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Permission denied",
    );
    expect(dialog()).not.toBeNull();
  });

  it("hides POSIX chmod controls when permissions are unavailable (e.g. Windows local entries)", async () => {
    vi.mocked(api.localList).mockResolvedValueOnce({
      path: "C:\\Projects",
      entries: [
        {
          name: "readme.md",
          path: "C:\\Projects\\readme.md",
          isDir: false,
          isSymlink: false,
          size: 512,
          modified: 1_700_000_000,
          permissions: null,
          owner: null,
          group: null,
        },
      ],
    });
    vi.mocked(api.localStat).mockResolvedValueOnce({
      name: "readme.md",
      path: "C:\\Projects\\readme.md",
      isDir: false,
      isSymlink: false,
      size: 512,
      modified: 1_700_000_000,
      accessed: 1_700_000_100,
      permissions: null,
      owner: null,
      group: null,
      linkTarget: null,
    });

    await mount();
    await openEntryContextMenu("readme.md");
    await clickMenuItem("Properties…");

    const facts = factMap();
    expect(facts.get("Size")).toBe("512 B");
    expect(
      container.querySelector('[aria-label="Octal permissions"]'),
    ).toBeNull();
    expect(
      [...container.querySelectorAll("button")].some(
        (btn) => btn.textContent === "Apply",
      ),
    ).toBe(false);
  });
});
