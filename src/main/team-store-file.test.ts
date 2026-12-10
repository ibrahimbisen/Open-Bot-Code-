// The two methods the Rust Team host uses (`exportFileText`, `adoptFileText`) on a real TeamStore with a real file.
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { runCauseEffect } from "../backend/effect-boundary";
import { TeamStore } from "./team-store";

let dir = "";
beforeEach(async () => {
  dir = await mkdtemp(join(tmpdir(), "team-store-file-"));
});
afterEach(async () => {
  await rm(dir, { recursive: true, force: true });
});

async function configured() {
  const path = join(dir, "team.json");
  const store = new TeamStore(path);
  await runCauseEffect(store.initialize());
  await runCauseEffect(store.configure("Acme Team Server", "owner.one", "a long enough password"));
  return { store, path };
}

describe("TeamStore file hand-over for the Rust host", () => {
  it("exports the file text and takes a changed file back", async () => {
    const { store, path } = await configured();
    const login = await runCauseEffect(store.login("owner.one", "a long enough password"));
    expect(store.authenticateSession(login.sessionToken)).not.toBeNull();
    const before = store.revision;
    const file = JSON.parse(store.exportFileText());
    expect(file.version).toBe(2);
    // What the Rust host returns after a logout: the same file without the session.
    file.hosts[0].sessions = [];
    expect(await runCauseEffect(store.adoptFileText(`${JSON.stringify(file)}\n`, before))).toBe(true);
    expect(store.authenticateSession(login.sessionToken)).toBeNull();
    expect(store.revision).toBeGreaterThan(before);
    expect(JSON.parse(await readFile(path, "utf8")).hosts[0].sessions).toEqual([]);
    expect(store.configured).toBe(true);
  });

  it("refuses a file that was prepared on old data", async () => {
    const { store, path } = await configured();
    const before = store.revision;
    const stale = store.exportFileText();
    await runCauseEffect(store.login("owner.one", "a long enough password"));
    expect(await runCauseEffect(store.adoptFileText(stale, before))).toBe(false);
    expect(JSON.parse(await readFile(path, "utf8")).hosts[0].sessions).toHaveLength(1);
  });

  it("keeps the old data when the new file is damaged", async () => {
    const { store } = await configured();
    await expect(runCauseEffect(store.adoptFileText("not json", store.revision))).rejects.toBeDefined();
    expect(store.configured).toBe(true);
    expect(store.getIdentity()?.serverName).toBe("Acme Team Server");
  });

  it("knows its in-memory WebRTC sessions", async () => {
    const { store } = await configured();
    const opened = store.openRemoteSession({ sessionId: "s1", membershipId: "m1", userId: "u1", role: "member" });
    expect(store.isRemoteSessionToken(opened.sessionToken)).toBe(true);
    expect(store.isRemoteSessionToken("other")).toBe(false);
  });

  it("hands the live WebRTC sessions to the Rust host without their tokens, in the order they were opened", async () => {
    const { store } = await configured();
    const first = store.openRemoteSession({ sessionId: "s1", membershipId: "m1", userId: "u1", role: "member" });
    store.openRemoteSession({ sessionId: "s2", membershipId: "m2", userId: "u2", role: "admin" });
    store.openRemoteSession({ sessionId: "old", membershipId: "m3", userId: "u3", role: "member", expiresAt: 1 });
    const snapshot = store.remoteSessionSnapshot();
    expect(snapshot.map((session) => session.sessionId)).toEqual(["s1", "s2"]);
    expect(snapshot[0]).toEqual({
      sessionId: "s1",
      member: first.member,
      createdAt: expect.any(String),
      sessionExpiresAt: first.sessionExpiresAt,
    });
    expect(JSON.stringify(snapshot)).not.toContain(first.sessionToken);
    // A copy: changing it changes nothing in the store.
    const copy = snapshot[0];
    if (copy) copy.member.role = "owner";
    expect(store.listMembers().find((member) => member.id === "m1")?.role).toBe("member");
  });
});
