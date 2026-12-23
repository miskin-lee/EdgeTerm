import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const backendEvents = vi.hoisted(() => ({
  authPrompt: null as ((prompt: import("../types").AuthPrompt) => void) | null,
}));

vi.mock("../platform", () => ({ IS_MAC: true, IS_WINDOWS: false }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onCloseRequested: async () => () => {},
    onResized: async () => () => {},
    isFullscreen: async () => false,
    isMaximized: async () => false,
    setTitle: async () => {},
    close: async () => {},
    startDragging: async () => {},
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async () => () => {},
  }),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/plugin-process", () => ({
  exit: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("../updater", () => ({
  useUpdater: () => ({
    appVersion: "1.1.0",
    portable: false,
    state: { phase: "idle" as const },
    checkForUpdates: vi.fn().mockResolvedValue(undefined),
    dismiss: vi.fn(),
    installUpdate: vi.fn().mockResolvedValue(undefined),
  }),
}));
vi.mock("../api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api")>()),
  listProfiles: vi.fn().mockResolvedValue([]),
  listSessionGroups: vi.fn().mockResolvedValue([]),
  listSenderCommands: vi.fn().mockResolvedValue([]),
  listSystemFonts: vi.fn().mockResolvedValue([]),
  systemMonospaceFamily: vi.fn().mockResolvedValue(null),
  showMainWindow: vi.fn().mockResolvedValue(undefined),
  finishMainWindow: vi.fn().mockResolvedValue(undefined),
  setStartupTheme: vi.fn().mockResolvedValue(undefined),
  defaultRecordingDir: vi.fn().mockResolvedValue("/recordings"),
  saveProfile: vi.fn(),
  openSession: vi.fn(),
  closeSession: vi.fn().mockResolvedValue(undefined),
  resizeSession: vi.fn().mockResolvedValue(undefined),
  answerAuthPrompt: vi.fn().mockResolvedValue(undefined),
  acceptHostKey: vi.fn().mockResolvedValue(undefined),
  onSessionOutput: vi.fn().mockResolvedValue(() => {}),
  onSessionState: vi.fn().mockResolvedValue(() => {}),
  onQuitRequested: vi.fn().mockResolvedValue(() => {}),
  onRemoteEditState: vi.fn().mockResolvedValue(() => {}),
  onAuthPrompt: vi.fn().mockImplementation(async (handler) => {
    backendEvents.authPrompt = handler;
    return () => {
      if (backendEvents.authPrompt === handler) backendEvents.authPrompt = null;
    };
  }),
}));

import App from "../App";
import { openSession } from "../actions";
import * as api from "../api";
import { useStore } from "../store";
import {
  allControllers,
  disposeController,
  getController,
} from "../terminalRegistry";
import type {
  AuthPrompt,
  OpenSessionOutcome,
  SessionProfile,
} from "../types";

(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const initialState = useStore.getState();

const sshProfile: SessionProfile = {
  id: "prod-ssh",
  name: "Prod Server",
  kind: "ssh",
  host: "prod.example",
  port: 22,
  username: "ops",
  auth: "password",
};

function connectedOutcome(
  id: string,
  profile: SessionProfile,
): OpenSessionOutcome {
  return {
    status: "connected",
    info: {
      id,
      profileId: profile.id || null,
      name: profile.name || "ssh",
      kind: profile.kind,
      protocol: "ssh",
      address: `${profile.host ?? "localhost"}:${profile.port ?? 22}`,
      color: profile.color ?? null,
      supportsRemoteFiles: true,
    },
  };
}

function passwordChallenge(id: string, sessionId: string): AuthPrompt {
  return {
    id,
    sessionId,
    address: "prod.example:22",
    username: "ops",
    name: "Password Required",
    instructions: "",
    prompts: [{ prompt: "Password:", echo: false }],
  };
}

async function flushUi() {
  await act(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, 25));
  });
}

describe("terminal focus after password login and modal dialogs (#118)", () => {
  let container: HTMLDivElement;
  let root: Root;

  const setInputValue = (input: HTMLInputElement, value: string) => {
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };

  beforeEach(async () => {
    vi.clearAllMocks();
    backendEvents.authPrompt = null;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
    Element.prototype.scrollIntoView = vi.fn();
    useStore.setState({ ...initialState }, true);
    vi.mocked(api.listProfiles).mockResolvedValue([sshProfile]);
    vi.mocked(api.saveProfile).mockImplementation(async (profile) => ({
      ...profile,
      id: profile.id || "saved-ssh",
      password: null,
      passphrase: null,
    }));

    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
    await act(async () => root.render(createElement(App)));
    await flushUi();
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    for (const controller of allControllers()) {
      disposeController(controller.sessionId);
    }
    useStore.setState({ ...initialState }, true);
    vi.unstubAllGlobals();
  });

  it("focuses the terminal after submitting the password popup with Enter", async () => {
    let finishConnect!: (outcome: OpenSessionOutcome) => void;
    let connectingId = "";
    vi.mocked(api.openSession).mockImplementation(
      (_profile, id) =>
        new Promise<OpenSessionOutcome>((resolve) => {
          connectingId = id;
          finishConnect = resolve;
        }),
    );

    let openTask!: Promise<string | null>;
    await act(async () => {
      openTask = openSession(sshProfile);
      await vi.waitFor(() => expect(connectingId).not.toBe(""));
    });

    // Server asks for the password mid-handshake before the animation frame
    // that TerminalHost scheduled on mount fires.
    act(() => {
      backendEvents.authPrompt?.(
        passwordChallenge("challenge-1", connectingId),
      );
    });
    const passwordInput = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="password"]',
    )!;
    expect(passwordInput).not.toBeNull();
    expect(document.activeElement).toBe(passwordInput);

    // A pending rAF from TerminalHost must not steal focus while the password
    // popup is on screen.
    await flushUi();
    expect(document.activeElement).toBe(passwordInput);

    setInputValue(passwordInput, "hunter2");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });
    expect(api.answerAuthPrompt).toHaveBeenCalledExactlyOnceWith(
      "challenge-1",
      ["hunter2"],
    );
    expect(container.querySelector(".auth-prompt-dialog")).toBeNull();

    // Even before the SSH channel finishes opening, focus is back on the
    // terminal rather than stranded on <body>.
    const controller = getController(connectingId)!;
    expect(controller).toBeDefined();
    expect(document.activeElement).toBe(controller.term.textarea);

    await act(async () => {
      finishConnect(connectedOutcome(connectingId, sshProfile));
      await openTask;
    });
    await flushUi();

    expect(
      useStore.getState().tabs.find((tab) => tab.info.id === connectingId)
        ?.state,
    ).toBe("connected");
    expect(document.activeElement).toBe(controller.term.textarea);
  });

  it("handles multi-round auth prompts and leaves focus on the terminal once logged in", async () => {
    let finishConnect!: (outcome: OpenSessionOutcome) => void;
    let connectingId = "";
    vi.mocked(api.openSession).mockImplementation(
      (_profile, id) =>
        new Promise<OpenSessionOutcome>((resolve) => {
          connectingId = id;
          finishConnect = resolve;
        }),
    );

    let openTask!: Promise<string | null>;
    await act(async () => {
      openTask = openSession(sshProfile);
    });
    await flushUi();
    expect(connectingId).not.toBe("");

    act(() => {
      backendEvents.authPrompt?.(
        passwordChallenge("round-password", connectingId),
      );
    });
    const round1Input = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="password"]',
    )!;
    expect(document.activeElement).toBe(round1Input);
    setInputValue(round1Input, "hunter2");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });

    // Server follows up with a TOTP round.
    act(() => {
      backendEvents.authPrompt?.({
        id: "round-totp",
        sessionId: connectingId,
        address: "prod.example:22",
        username: "ops",
        name: "Two-Factor Authentication",
        instructions: "",
        prompts: [{ prompt: "Verification code:", echo: true }],
      });
    });
    const round2Input = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="text"]',
    )!;
    expect(document.activeElement).toBe(round2Input);
    setInputValue(round2Input, "424242");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });

    await act(async () => {
      finishConnect(connectedOutcome(connectingId, sshProfile));
      await openTask;
    });
    await flushUi();

    expect(api.answerAuthPrompt).toHaveBeenNthCalledWith(1, "round-password", [
      "hunter2",
    ]);
    expect(api.answerAuthPrompt).toHaveBeenNthCalledWith(2, "round-totp", [
      "424242",
    ]);
    expect(document.activeElement).toBe(
      getController(connectingId)!.term.textarea,
    );
  });

  it("returns focus to the terminal when a password prompt is cancelled with Escape", async () => {
    let failConnect!: (reason: Error) => void;
    let connectingId = "";
    vi.mocked(api.openSession).mockImplementation(
      (_profile, id) =>
        new Promise<OpenSessionOutcome>((_resolve, reject) => {
          connectingId = id;
          failConnect = reject;
        }),
    );

    let openTask!: Promise<string | null>;
    await act(async () => {
      openTask = openSession(sshProfile);
    });
    await flushUi();

    act(() => {
      backendEvents.authPrompt?.(
        passwordChallenge("cancel-round", connectingId),
      );
    });
    expect(
      container.querySelector('.auth-prompt-dialog input[type="password"]'),
    ).toBe(document.activeElement);

    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    await act(async () => {
      failConnect(new Error("authentication for ops was cancelled"));
      await openTask;
    });
    await flushUi();

    expect(api.answerAuthPrompt).toHaveBeenCalledExactlyOnceWith(
      "cancel-round",
      null,
    );
    // Focus is on the locked terminal so Enter-to-retry works immediately.
    expect(document.activeElement).toBe(
      getController(connectingId)!.term.textarea,
    );
  });

  it("focuses the terminal after connecting from New Session with Ask-on-connect password", async () => {
    let finishConnect!: (outcome: OpenSessionOutcome) => void;
    let connectingId = "";
    vi.mocked(api.openSession).mockImplementation(
      (_profile, id) =>
        new Promise<OpenSessionOutcome>((resolve) => {
          connectingId = id;
          finishConnect = resolve;
        }),
    );

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>('[aria-label="New session"]')!
        .click();
    });
    await flushUi();
    expect(container.querySelector(".session-dialog")).not.toBeNull();

    const hostInput = [
      ...container.querySelectorAll<HTMLLabelElement>(
        ".session-dialog .session-field",
      ),
    ]
      .find(
        (label) =>
          label.querySelector(".session-field-label")?.textContent === "Host",
      )!
      .querySelector("input")!;
    const userInput = [
      ...container.querySelectorAll<HTMLLabelElement>(
        ".session-dialog .session-field",
      ),
    ]
      .find(
        (label) =>
          label.querySelector(".session-field-label")?.textContent ===
          "Username",
      )!
      .querySelector("input")!;
    setInputValue(hostInput, "fresh.example");
    setInputValue(userInput, "root");

    const connectBtn = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".session-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Connect")!;
    await act(async () => {
      connectBtn.focus();
      connectBtn.click();
    });
    await flushUi();
    expect(connectingId).not.toBe("");

    // AuthPromptDialog opens over SessionDialog while open_session is pending.
    act(() => {
      backendEvents.authPrompt?.(
        passwordChallenge("dialog-ask", connectingId),
      );
    });
    const passwordInput = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="password"]',
    )!;
    expect(document.activeElement).toBe(passwordInput);
    setInputValue(passwordInput, "secret");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });

    await act(async () => {
      finishConnect(connectedOutcome(connectingId, sshProfile));
    });
    await flushUi();

    expect(container.querySelector(".session-dialog")).toBeNull();
    expect(container.querySelector(".auth-prompt-dialog")).toBeNull();
    expect(document.activeElement).toBe(
      getController(connectingId)!.term.textarea,
    );
  });

  it("keeps focus on HostKeyDialog when SessionDialog transitions to it, then focuses the terminal on accept", async () => {
    let attempt = 0;
    let connectedId = "";
    vi.mocked(api.openSession).mockImplementation(async (profile, id) => {
      attempt += 1;
      connectedId = id;
      if (attempt === 1) {
        return {
          status: "hostKeyChanged",
          change: {
            host: "prod.example",
            port: 22,
            keyType: "ssh-ed25519",
            fingerprint: "SHA256:newkey",
            publicKey: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA",
            knownHosts: "/Users/ops/.ssh/known_hosts",
            line: 12,
            message: "host key changed",
          },
        };
      }
      return connectedOutcome(id, profile);
    });

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>('[aria-label="New session"]')!
        .click();
    });
    await flushUi();

    const connectBtn = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".session-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Connect")!;
    await act(async () => {
      connectBtn.click();
    });
    await flushUi();

    expect(container.querySelector(".session-dialog")).toBeNull();
    const hostKeyCancel = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".host-key-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Cancel")!;
    expect(document.activeElement).toBe(hostKeyCancel);

    const acceptBtn = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".host-key-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Accept New Key")!;
    await act(async () => {
      acceptBtn.click();
    });
    await flushUi();

    expect(api.acceptHostKey).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ host: "prod.example", port: 22 }),
      true,
    );
    expect(container.querySelector(".host-key-dialog")).toBeNull();
    expect(document.activeElement).toBe(
      getController(connectedId)!.term.textarea,
    );
  });

  it("adds an additional host key without replacing existing entries when clicking Add Key (#129)", async () => {
    let attempt = 0;
    let connectedId = "";
    vi.mocked(api.openSession).mockImplementation(async (profile, id) => {
      attempt += 1;
      connectedId = id;
      if (attempt === 1) {
        return {
          status: "hostKeyChanged",
          change: {
            host: "vip.example",
            port: 22,
            keyType: "ssh-rsa",
            fingerprint: "SHA256:/zZeU3072",
            publicKey: "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQC7",
            knownHosts: "/Users/ops/.ssh/known_hosts",
            line: 6,
            message: "host key changed",
          },
        };
      }
      return connectedOutcome(id, profile);
    });

    await act(async () => {
      await openSession({ ...sshProfile, host: "vip.example" });
    });
    await flushUi();

    const addBtn = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".host-key-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Add Key")!;
    expect(addBtn).toBeDefined();

    await act(async () => {
      addBtn.click();
    });
    await flushUi();

    expect(api.acceptHostKey).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        host: "vip.example",
        port: 22,
        fingerprint: "SHA256:/zZeU3072",
      }),
      false,
    );
    expect(container.querySelector(".host-key-dialog")).toBeNull();
    expect(
      useStore.getState().tabs.find((tab) => tab.info.id === connectedId)
        ?.state,
    ).toBe("connected");
    expect(document.activeElement).toBe(
      getController(connectedId)!.term.textarea,
    );
  });

  it("does not steal focus from the session filter input when a background handshake completes without a modal", async () => {
    let finishConnect!: (outcome: OpenSessionOutcome) => void;
    let connectingId = "";
    vi.mocked(api.openSession).mockImplementation(
      (_profile, id) =>
        new Promise<OpenSessionOutcome>((resolve) => {
          connectingId = id;
          finishConnect = resolve;
        }),
    );

    let openTask!: Promise<string | null>;
    await act(async () => {
      openTask = openSession(sshProfile);
    });
    await flushUi();

    const filterInput = container.querySelector<HTMLInputElement>(
      '[aria-label="Filter sessions"]',
    )!;
    act(() => filterInput.focus());
    expect(document.activeElement).toBe(filterInput);

    await act(async () => {
      finishConnect(connectedOutcome(connectingId, sshProfile));
      await openTask;
    });
    await flushUi();

    expect(document.activeElement).toBe(filterInput);
  });

  it("prompts for username then password when connecting without a saved username (#90)", async () => {
    let finishConnect!: (outcome: OpenSessionOutcome) => void;
    let connectingId = "";
    let openedProfile!: SessionProfile;
    vi.mocked(api.openSession).mockImplementation(
      (profile, id) =>
        new Promise<OpenSessionOutcome>((resolve) => {
          openedProfile = profile;
          connectingId = id;
          finishConnect = resolve;
        }),
    );

    await act(async () => {
      container
        .querySelector<HTMLButtonElement>('[aria-label="New session"]')!
        .click();
    });
    await act(async () => {
      await vi.waitFor(() =>
        expect(container.querySelector(".session-dialog")).not.toBeNull(),
      );
    });
    await flushUi();

    const hostInput = [
      ...container.querySelectorAll<HTMLLabelElement>(
        ".session-dialog .session-field",
      ),
    ]
      .find(
        (label) =>
          label.querySelector(".session-field-label")?.textContent === "Host",
      )!
      .querySelector("input")!;
    const userInput = [
      ...container.querySelectorAll<HTMLLabelElement>(
        ".session-dialog .session-field",
      ),
    ]
      .find(
        (label) =>
          label.querySelector(".session-field-label")?.textContent ===
          "Username",
      )!
      .querySelector("input")!;

    expect(userInput.placeholder).toBe("Ask on connect");
    setInputValue(hostInput, "fresh.example");
    setInputValue(userInput, "   ");

    const connectBtn = [
      ...container.querySelectorAll<HTMLButtonElement>(
        ".session-dialog button",
      ),
    ].find((btn) => btn.textContent?.trim() === "Connect")!;
    await act(async () => {
      connectBtn.click();
      await vi.waitFor(() => expect(connectingId).not.toBe(""));
    });
    await flushUi();

    expect(connectingId).not.toBe("");
    expect(openedProfile?.username).toBeNull();
    expect(vi.mocked(api.saveProfile)).toHaveBeenCalledWith(
      expect.objectContaining({ host: "fresh.example", username: null }),
    );

    // Saved session tooltip omits leading "@" when no username is saved.
    const savedTitles = [
      ...container.querySelectorAll<HTMLElement>("[title]"),
    ].map((el) => el.getAttribute("title"));
    expect(savedTitles).toContain("fresh.example:22");
    expect(savedTitles).not.toContain("@fresh.example:22");

    // Round 1: Username Required (username is empty, so subtitle has no "as").
    act(() => {
      backendEvents.authPrompt?.({
        id: "ask-user",
        sessionId: connectingId,
        address: "fresh.example:22",
        username: "",
        name: "Username Required",
        instructions: "",
        prompts: [{ prompt: "Username:", echo: true }],
      });
    });
    expect(
      container.querySelector(".auth-prompt-dialog .confirm-dialog-body > span")
        ?.textContent,
    ).toBe("Signing in to fresh.example:22.");
    const usernamePromptInput = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="text"]',
    )!;
    expect(document.activeElement).toBe(usernamePromptInput);
    setInputValue(usernamePromptInput, "alice");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });

    // Round 2: Password Required (now includes the typed username).
    act(() => {
      backendEvents.authPrompt?.({
        id: "ask-pass",
        sessionId: connectingId,
        address: "fresh.example:22",
        username: "alice",
        name: "Password Required",
        instructions: "",
        prompts: [{ prompt: "Password:", echo: false }],
      });
    });
    expect(
      container.querySelector(".auth-prompt-dialog .confirm-dialog-body > span")
        ?.textContent,
    ).toBe("Signing in to fresh.example:22 as alice.");
    const passwordInput = container.querySelector<HTMLInputElement>(
      '.auth-prompt-dialog input[type="password"]',
    )!;
    expect(document.activeElement).toBe(passwordInput);
    setInputValue(passwordInput, "secret");
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("form.auth-prompt-dialog")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });

    await act(async () => {
      finishConnect(connectedOutcome(connectingId, openedProfile!));
    });
    await flushUi();

    expect(api.answerAuthPrompt).toHaveBeenNthCalledWith(1, "ask-user", [
      "alice",
    ]);
    expect(api.answerAuthPrompt).toHaveBeenNthCalledWith(2, "ask-pass", [
      "secret",
    ]);
    expect(container.querySelector(".auth-prompt-dialog")).toBeNull();
    expect(document.activeElement).toBe(
      getController(connectingId)!.term.textarea,
    );
  });
});
