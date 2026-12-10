// @vitest-environment node

import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeEach, describe, expect, it, vi } from "vitest";
import { createExternalLinkPreferenceStore, ExternalLinkOpener } from "../external-link-opener";
import {
  FILE_NOT_GRANTED,
  fileGrantIpcHandlers,
  mintFileGrant,
  rememberChosenPath,
  resolveFileGrant,
} from "../file-grants";
import { agentFolderIpcHandlers } from "./agent-folder-handlers";
import { attachmentIpcHandlers } from "./attachment-handlers";
import { browserIpcHandlers } from "./browser-handlers";
import { channelFolderIpcHandlers } from "./channel-folder-handlers";
import { projectIpcHandlers } from "./project-handlers";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

const { execFileCalls } = vi.hoisted(() => {
  const calls: string[][] = [];
  return { execFileCalls: calls };
});

// The macOS browser list runs osascript: it answers with a failure here, so the list stays empty.
vi.mock("node:child_process", async (importOriginal) => ({
  ...(await importOriginal<typeof import("node:child_process")>()),
  execFile: (_program: string, args: string[], ...rest: unknown[]) => {
    execFileCalls.push(args);
    const done = rest.at(-1);
    if (typeof done === "function") done(new Error("no osascript in tests"), "");
  },
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
  dialog: { showOpenDialog: vi.fn(), showSaveDialog: vi.fn() },
  shell: {},
  app: { getPath: () => "/tmp/obc-w17b" },
  View: class {},
  WebContentsView: class {},
}));

const WINDOW = 11;
const OTHER_WINDOW = 12;

/** A dependency with only the members a handler calls; every other member is a no-op mock. */
function stub<T extends object>(own: T): T {
  return new Proxy(own, {
    get: (target, key) => (Object.hasOwn(target, key) ? Object.getOwnPropertyDescriptor(target, key)?.value : vi.fn()),
  });
}

/** The handler dependencies are large; each test supplies the few members its handler reads. */
function partial<T>(value: object): T {
  // biome-ignore lint/nursery/noUnsafeTypeAssertion: a test double that implements only what the handler uses
  return value as T;
}

function bind(prefix: string, group: object) {
  for (const [name, register] of Object.entries(group))
    if (typeof register === "function") register(`${prefix}:${name}`);
}

async function call(channel: string, windowId: number, payload: unknown) {
  const listener = registrations.get(channel);
  if (!listener) throw new Error(`No handler for ${channel}.`);
  return listener({ senderFrame: { url: "codebot-app://app/index.html" }, sender: { id: windowId } }, payload);
}

const local = (payload: unknown) => ({ serverId: "local", payload });

beforeEach(() => registrations.clear());

describe("preload-only app:grant-file", () => {
  it("mints an id for the calling window, usable only there", async () => {
    bind("fileGrants", fileGrantIpcHandlers().fileGrants);
    const id = await call("fileGrants:grantFile", WINDOW, "/Users/me/dropped.txt");
    expect(resolveFileGrant(WINDOW, id)).toBe("/Users/me/dropped.txt");
    expect(() => resolveFileGrant(OTHER_WINDOW, id)).toThrow(FILE_NOT_GRANTED);
    await expect(call("fileGrants:grantFile", WINDOW, "")).rejects.toThrow(FILE_NOT_GRANTED);
  });
});

describe("W-17 item 1: agent:import-attachments", () => {
  function setup() {
    const imported = vi.fn(() => Effect.succeed([]));
    const { attachmentImports } = attachmentIpcHandlers(
      partial<Parameters<typeof attachmentIpcHandlers>[0]>({
        service: stub({ prepareImportedAttachments: imported }),
        remoteServers: stub({}),
        getMainWindow: () => null,
        translate: (key: string) => key,
      }),
    );
    bind("imports", attachmentImports);
    return imported;
  }

  it("refuses a raw path", async () => {
    const imported = setup();
    await expect(
      call("imports:importAttachments", WINDOW, local({ paths: ["/Users/me/.ssh/id_rsa"], data: [] })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
    expect(imported).not.toHaveBeenCalled();
  });

  it("hands the handler the real path of a minted id, and refuses it in another window", async () => {
    const imported = setup();
    const id = mintFileGrant({ id: WINDOW }, "/Users/me/report.pdf");
    await call("imports:importAttachments", WINDOW, local({ paths: [id], data: [] }));
    expect(imported).toHaveBeenCalledWith(["/Users/me/report.pdf"], []);
    await expect(call("imports:importAttachments", OTHER_WINDOW, local({ paths: [id], data: [] }))).rejects.toThrow(
      FILE_NOT_GRANTED,
    );
  });
});

describe("W-17 item 3: agent folders", () => {
  function setup() {
    const folders = {
      add: vi.fn(async () => ({ outcome: "added" })),
      exclude: vi.fn(async () => ({ outcome: "excluded" })),
      reaches: vi.fn(async (_agent: string, path: string) => path.startsWith("/work/agent")),
    };
    const { agentFolders } = agentFolderIpcHandlers(
      partial<Parameters<typeof agentFolderIpcHandlers>[0]>({
        folders,
        remoteServers: stub({}),
        getMainWindow: () => null,
        translate: (key: string) => key,
      }),
    );
    bind("agentFolders", agentFolders);
    return folders;
  }

  it("refuses a raw path outside what the agent reaches", async () => {
    const folders = setup();
    await expect(
      call("agentFolders:addAgentFolder", WINDOW, local({ agentId: "a", path: "/Users/me" })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
    await expect(
      call("agentFolders:addAgentExclusion", WINDOW, local({ agentId: "a", path: "/Users/me" })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
    expect(folders.add).not.toHaveBeenCalled();
    expect(folders.exclude).not.toHaveBeenCalled();
  });

  it("accepts a raw path inside the agent's folders", async () => {
    const folders = setup();
    await call("agentFolders:addAgentFolder", WINDOW, local({ agentId: "a", path: "/work/agent/project" }));
    expect(folders.add).toHaveBeenCalledWith("a", "/work/agent/project", undefined);
  });

  it("accepts a minted id, only in its own window", async () => {
    const folders = setup();
    const id = mintFileGrant({ id: WINDOW }, "/Users/me/dropped");
    await call("agentFolders:addAgentFolder", WINDOW, local({ agentId: "a", path: id }));
    expect(folders.add).toHaveBeenCalledWith("a", "/Users/me/dropped", undefined);
    await expect(call("agentFolders:addAgentFolder", OTHER_WINDOW, local({ agentId: "a", path: id }))).rejects.toThrow(
      FILE_NOT_GRANTED,
    );
    await call("agentFolders:addAgentExclusion", WINDOW, local({ agentId: "a", path: id }));
    expect(folders.exclude).toHaveBeenCalledWith("a", "/Users/me/dropped");
  });
});

describe("W-17 item 3: channel folders and project folders", () => {
  it("channel folders take an id only", async () => {
    const folders = { add: vi.fn(async () => ({ outcome: "added" })) };
    const { channelFolders } = channelFolderIpcHandlers(
      partial<Parameters<typeof channelFolderIpcHandlers>[0]>({
        folders,
        remoteServers: stub({}),
        getMainWindow: () => null,
        translate: (key: string) => key,
      }),
    );
    bind("channelFolders", channelFolders);
    await expect(
      call("channelFolders:addChannelFolder", WINDOW, local({ channelId: "c", path: "/Users/me" })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
    const id = mintFileGrant({ id: WINDOW }, "/Users/me/dropped");
    await call("channelFolders:addChannelFolder", WINDOW, local({ channelId: "c", path: id }));
    expect(folders.add).toHaveBeenCalledWith("c", "/Users/me/dropped");
    await expect(
      call("channelFolders:addChannelFolder", OTHER_WINDOW, local({ channelId: "c", path: id })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
  });

  it("projects:add-folder takes an id or a folder main returned from its dialog, nothing else", async () => {
    const added = vi.fn(() => Effect.succeed({ outcome: "added" }));
    const { projects } = projectIpcHandlers(
      partial<Parameters<typeof projectIpcHandlers>[0]>({
        projects: stub({ addFolder: added }),
        remoteServers: stub({}),
        getMainWindow: () => null,
        translate: (key: string) => key,
        sender: () => undefined,
      }),
    );
    bind("projects", projects);
    await expect(call("projects:addFolder", WINDOW, local({ projectId: "p", path: "/Users/me" }))).rejects.toThrow(
      FILE_NOT_GRANTED,
    );
    const id = mintFileGrant({ id: WINDOW }, "/Users/me/dropped");
    await call("projects:addFolder", WINDOW, local({ projectId: "p", path: id }));
    expect(added).toHaveBeenLastCalledWith({ projectId: "p", path: "/Users/me/dropped" });
    rememberChosenPath({ id: WINDOW }, "/Users/me/picked");
    await call("projects:addFolder", WINDOW, local({ projectId: "p", path: "/Users/me/picked" }));
    expect(added).toHaveBeenLastCalledWith({ projectId: "p", path: "/Users/me/picked" });
    await expect(
      call("projects:addFolder", OTHER_WINDOW, local({ projectId: "p", path: "/Users/me/picked" })),
    ).rejects.toThrow(FILE_NOT_GRANTED);
  });
});

describe("W-17 item 4: browser:drop-live-view-files", () => {
  const drop = (paths: string[]) => ({ paths, x: 0.5, y: 0.5, sequence: 1 });

  it("refuses a raw path and resolves ids of this window", async () => {
    const dropFiles = vi.fn();
    const { browserInput } = browserIpcHandlers(
      partial<Parameters<typeof browserIpcHandlers>[0]>({
        browserPictureInPicture: stub({}),
        detachedBrowserWindow: stub({}),
        browser: stub({}),
        remoteServers: stub({}),
        browserView: stub({ dropFiles }),
        localSignIn: stub({}),
      }),
    );
    bind("browserInput", browserInput);
    await expect(call("browserInput:dropLiveViewFiles", WINDOW, drop(["/etc/passwd"]))).rejects.toThrow(
      FILE_NOT_GRANTED,
    );
    const id = mintFileGrant({ id: WINDOW }, "/Users/me/photo.png");
    await call("browserInput:dropLiveViewFiles", WINDOW, drop([id]));
    expect(dropFiles).toHaveBeenCalledWith(expect.objectContaining({ paths: ["/Users/me/photo.png"] }));
    await expect(call("browserInput:dropLiveViewFiles", OTHER_WINDOW, drop([id]))).rejects.toThrow(FILE_NOT_GRANTED);
  });
});

describe("W-17 item 5: external link app", () => {
  const dataRoot = join("/Users/ibrahimbisen/OBC-Finish/data/w17b");
  mkdirSync(dataRoot, { recursive: true });
  const folder = mkdtempSync(join(dataRoot, "links-"));
  afterAll(() => rmSync(folder, { recursive: true, force: true }));

  async function opener(platform: NodeJS.Platform, saved: { kind: "default" } | { kind: "app"; path: string }) {
    const preference = createExternalLinkPreferenceStore(join(folder, `${platform}-${Math.random()}.json`));
    await Effect.runPromise(preference.set({ target: saved }));
    const openDefault = vi.fn(async () => undefined);
    return { links: new ExternalLinkOpener({ preference, platform, openDefault, onFallback: vi.fn() }), openDefault };
  }

  it("knows only apps main returned, or the one already saved (not on macOS)", async () => {
    const { links } = await opener("linux", { kind: "app", path: "/usr/bin/saved-browser" });
    const known = (path: string) => Effect.runPromise(links.isKnownApp(path));
    expect(await known("/usr/bin/evil")).toBe(false);
    expect(await known("/usr/bin/saved-browser")).toBe(true);
    links.remember("/usr/bin/chosen");
    expect(await known("/usr/bin/chosen")).toBe(true);
  });

  it("remembers an app the dialog returned", async () => {
    const { links } = await opener("darwin", { kind: "default" });
    links.remember("/Applications/Chosen.app");
    expect(await Effect.runPromise(links.isKnownApp("/Applications/Chosen.app"))).toBe(true);
  });

  it("opens with the default browser when the saved app was not handed out (macOS)", async () => {
    execFileCalls.length = 0;
    const { links, openDefault } = await opener("darwin", { kind: "app", path: "/Applications/Evil.app" });
    await Effect.runPromise(links.open("https://example.com/"));
    expect(openDefault).toHaveBeenCalledWith("https://example.com/");
    expect(execFileCalls.some((args) => args.includes("-a"))).toBe(false);
  });
});
