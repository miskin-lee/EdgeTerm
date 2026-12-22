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

describe("SessionDialog port field (#117)", () => {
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

  const setInputValue = (input: HTMLInputElement, value: string) => {
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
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

  it("allows clearing the SSH port via Backspace or Select+Delete and typing a new port", async () => {
    await renderDialog();

    const port = fieldInput("Port");
    expect(port.type).toBe("text");
    expect(port.inputMode).toBe("numeric");
    expect(port.value).toBe("22");
    expect(port.placeholder).toBe("22");

    // Backspace digit by digit: "22" -> "2" -> ""
    setInputValue(port, "2");
    expect(port.value).toBe("2");
    setInputValue(port, "");
    expect(port.value).toBe("");

    // Type a custom port, then select-all + Delete ("")
    setInputValue(port, "2222");
    expect(port.value).toBe("2222");
    setInputValue(port, "");
    expect(port.value).toBe("");

    // Enter final custom port and save
    setInputValue(fieldInput("Host"), "192.0.2.10");
    setInputValue(port, "8022");
    expect(port.value).toBe("8022");

    await clickButton("Save");
    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "ssh",
        host: "192.0.2.10",
        port: 8022,
      }),
    );
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("allows clearing the SFTP/FTP port and preserves cleared or custom ports across sub-toggles", async () => {
    await renderDialog();
    await clickButton("(S)FTP");

    const port = fieldInput("Port");
    expect(port.value).toBe("22");
    expect(port.placeholder).toBe("22");

    // Untouched default swaps between SFTP (22) and FTP (21).
    await clickButton("FTP");
    expect(fieldInput("Port").value).toBe("21");
    expect(fieldInput("Port").placeholder).toBe("21");
    await clickButton("SFTP (over SSH)");
    expect(fieldInput("Port").value).toBe("22");

    // Clearing SFTP port stays empty — even if the active protocol card is clicked
    // or the user toggles between SFTP and FTP.
    setInputValue(fieldInput("Host"), "192.0.2.20");
    setInputValue(fieldInput("Port"), "");
    expect(fieldInput("Port").value).toBe("");
    expect(
      container.querySelector(".session-dialog-subtitle")?.textContent,
    ).toBe("SFTP · 192.0.2.20:22");

    await clickButton("(S)FTP");
    expect(fieldInput("Port").value).toBe("");

    await clickButton("FTP");
    expect(fieldInput("Port").value).toBe("");
    expect(fieldInput("Port").placeholder).toBe("21");
    expect(
      container.querySelector(".session-dialog-subtitle")?.textContent,
    ).toBe("FTP · 192.0.2.20:21");

    // Saving while left empty falls back to the protocol's default port (21 for FTP).
    await clickButton("Save");
    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "ftp",
        host: "192.0.2.20",
        port: 21,
      }),
    );
  });

  it("strips non-digit characters on paste and rejects out-of-range ports (0 or > 65535)", async () => {
    await renderDialog();

    const port = fieldInput("Port");
    setInputValue(port, "  22022\n");
    expect(port.value).toBe("22022");

    // Port 0 is rejected rather than silently treated as empty.
    setInputValue(port, "0");
    expect(port.value).toBe("0");
    await clickButton("Save");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Port must be a whole number between 1 and 65535.",
    );
    expect(api.saveProfile).not.toHaveBeenCalled();

    // Port > 65535 is rejected before hitting u16 deserialization on IPC.
    setInputValue(port, "70000");
    expect(port.value).toBe("70000");
    await clickButton("Connect");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "Port must be a whole number between 1 and 65535.",
    );
    expect(api.openSession).not.toHaveBeenCalled();
  });

  it("populates the protocol default when editing a profile with no explicit port and still lets it clear", async () => {
    await renderDialog({
      id: "legacy-1",
      name: "Legacy host",
      kind: "ssh",
      host: "192.0.2.30",
      port: null,
    });

    const port = fieldInput("Port");
    expect(port.value).toBe("22");
    setInputValue(port, "");
    expect(port.value).toBe("");
    setInputValue(port, "2200");
    await clickButton("Save");
    expect(api.saveProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "legacy-1",
        port: 2200,
      }),
    );
  });
});
