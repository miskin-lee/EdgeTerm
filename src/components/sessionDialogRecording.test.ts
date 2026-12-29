import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../platform", () => ({ IS_MAC: true, IS_WINDOWS: false }));
vi.mock("../api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api")>()),
  saveProfile: vi.fn(),
  openSession: vi.fn(),
  resizeSession: vi.fn().mockResolvedValue(undefined),
  defaultRecordingDir: vi.fn().mockResolvedValue("/recordings"),
}));

import * as api from "../api";
import { useStore } from "../store";
import { allControllers, disposeController } from "../terminalRegistry";
import type { SessionProfile } from "../types";
import { SessionDialog } from "./SessionDialog";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const initialState = useStore.getState();

describe("SessionDialog recording format (#142)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let onClose = vi.fn<() => void>();

  const renderDialog = async (initial: SessionProfile | null = null) => {
    await act(async () => {
      root.render(
        createElement(SessionDialog, {
          initial,
          onClose,
        }),
      );
    });
  };

  const fieldInput = (label: string): HTMLInputElement => {
    const found = [...container.querySelectorAll("label.session-field")].find(
      (item) =>
        item.querySelector(".session-field-label")?.textContent?.trim() ===
        label,
    );
    expect(found, `field ${label}`).toBeDefined();
    return found!.querySelector("input")!;
  };

  const fieldSelect = (label: string): HTMLSelectElement => {
    const found = [...container.querySelectorAll("label.session-field")].find(
      (item) =>
        item.querySelector(".session-field-label")?.textContent?.trim() ===
        label,
    );
    expect(found, `select ${label}`).toBeDefined();
    return found!.querySelector("select")!;
  };

  const setInputValue = (input: HTMLInputElement, value: string) => {
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };

  const setSelectValue = (select: HTMLSelectElement, value: string) => {
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLSelectElement.prototype,
        "value",
      )!.set!.call(select, value);
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
  };

  const toggleRecording = async () => {
    const label = [...container.querySelectorAll("label.session-check")].find(
      (item) =>
        item.textContent?.includes("Record this session's output to a file"),
    );
    expect(label, "recording checkbox").toBeDefined();
    const checkbox = label!.querySelector("input")!;
    await act(async () => {
      checkbox.click();
    });
  };

  const clickButton = async (text: string) => {
    const found = [...container.querySelectorAll("button")].find((button) =>
      button.textContent?.trim().startsWith(text),
    );
    expect(found, `button ${text}`).toBeDefined();
    await act(async () => {
      found!.click();
    });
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
    onClose = vi.fn<() => void>();
    vi.mocked(api.saveProfile).mockImplementation(async (settings) => ({
      ...settings,
      id: settings.id || "saved-profile",
      password: null,
      passphrase: null,
    }));
    vi.mocked(api.openSession).mockImplementation(async (settings, id) => ({
      status: "connected",
      info: {
        id,
        profileId: settings.id || null,
        name: settings.name,
        kind: settings.kind,
        protocol: settings.kind,
        address: `${settings.host ?? "localhost"}:${settings.port ?? 22}`,
        color: settings.color ?? null,
        supportsRemoteFiles: settings.kind !== "ftp",
      },
    }));

    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    for (const controller of allControllers()) {
      disposeController(controller.sessionId);
    }
    vi.unstubAllGlobals();
  });

  it("defaults recording format to UTF-8 plain text (recordFormat: null)", async () => {
    await renderDialog();

    setInputValue(fieldInput("Host"), "10.131.1.253");
    await toggleRecording();

    const format = fieldSelect("Format");
    expect(format.value).toBe("text");
    expect(container.textContent).toContain(
      "saved as clean UTF-8 plain text ready to open in any editor",
    );

    await clickButton("Save");
    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "ssh",
        host: "10.131.1.253",
        record: true,
        recordFormat: null,
      }),
    );
  });

  it("persists 'raw' when Raw stream format is selected on an existing profile", async () => {
    await renderDialog({
      id: "sw-1",
      name: "Huawei-S5735",
      kind: "ssh",
      host: "10.131.1.253",
      port: 22,
      encoding: "gbk",
      record: true,
      recordFormat: null,
    });

    const format = fieldSelect("Format");
    expect(format.value).toBe("text");
    setSelectValue(format, "raw");
    expect(format.value).toBe("raw");
    expect(container.textContent).toContain(
      "replays in a terminal with cat",
    );

    await clickButton("Save");
    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "sw-1",
        record: true,
        recordFormat: "raw",
      }),
    );
  });

  it("clears recording fields when saving a file-transfer (S)FTP profile", async () => {
    await renderDialog({
      id: "sftp-1",
      name: "Files",
      kind: "ssh",
      host: "192.0.2.20",
      port: 22,
      record: true,
      recordDir: "/tmp/logs",
      recordFormat: "raw",
    });

    await clickButton("(S)FTP");
    await clickButton("Save");

    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "sftp",
        record: false,
        recordDir: null,
        recordFormat: null,
      }),
    );
  });
});
