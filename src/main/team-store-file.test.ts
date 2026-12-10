// The two methods the Rust Team host uses (`exportFileText`, `adoptFileText`) on a real TeamStore with a real file.
import { randomBytes, scryptSync } from "node:crypto";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { runCauseEffect } from "../backend/effect-boundary";
import { TeamStore } from "./team-store";

// A password check or hash is where a TypeScript flow waits with the data in hand. `afterHash` runs when a hash is
// done and before the flow sees it: the moment the Rust front saves a change (`adoptFileText`) during the hash.
const hashes: { count: number; afterHash: (() => Promise<void>) | undefined } = vi.hoisted(() => ({
  count: 0,
  afterHash: undefined,
}));
vi.mock("node:crypto", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:crypto")>();
  type Done = (error: Error | null, key?: Buffer) => void;
  function scrypt(
    password: string,
    salt: string,
    keylen: number,
    optionsOrDone: import("node:crypto").ScryptOptions | Done,
    maybeDone?: Done,
  ) {
    const done = typeof optionsOrDone === "function" ? optionsOrDone : maybeDone;
    const options = typeof optionsOrDone === "function" ? {} : optionsOrDone;
    if (!done) throw new TypeError("scrypt needs a callback.");
    actual.scrypt(password, salt, keylen, options, (error, key) => {
      hashes.count += 1;
      const afterHash = hashes.afterHash;
      if (error || !afterHash) return done(error, key);
      afterHash().then(
        () => done(null, key),
        (failure: unknown) => done(failure instanceof Error ? failure : new Error(String(failure))),
      );
    });
  }
  return { ...actual, scrypt, default: { ...actual, scrypt } };
});

let dir = "";
beforeEach(async () => {
  dir = await mkdtemp(join(tmpdir(), "team-store-file-"));
  hashes.count = 0;
  hashes.afterHash = undefined;
});
afterEach(async () => {
  hashes.afterHash = undefined;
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

const PASSWORD = "a long enough password";
const NEXT_PASSWORD = "the next long password";
const CHANGED = "The signed-in account changed while the request was in flight.";

/** The parts of the stored team file these tests change (the rest is kept as it is). */
interface FileMember {
  id: string;
  username: string;
  role: string;
  passwordSalt?: string;
  passwordHash?: string;
}
interface FileHost {
  serverId: string;
  serverName: string;
  members: FileMember[];
}

/** What the Rust front does with a request: take the file, change the host, save it with `adoptFileText`. */
async function rustSaves(store: TeamStore, change: (host: FileHost) => void) {
  const file: { hosts: FileHost[] } = JSON.parse(store.exportFileText());
  const host = file.hosts[0];
  if (!host) throw new Error("The file has no host.");
  change(host);
  expect(await runCauseEffect(store.adoptFileText(`${JSON.stringify(file)}\n`, store.revision))).toBe(true);
}

/** Runs `change` as a Rust save after each of the next `times` hashes. Returns the count of saves so far. */
function rustSavesDuringHashes(store: TeamStore, times: number, change: (host: FileHost) => void) {
  let saves = 0;
  hashes.count = 0;
  hashes.afterHash = async () => {
    if (saves >= times) return;
    saves += 1;
    await rustSaves(store, change);
  };
  return () => saves;
}

function owner(host: FileHost): FileMember {
  const found = host.members.find((member) => member.role === "owner");
  if (!found) throw new Error("The host has no owner.");
  return found;
}

/** Credentials of `password` with a new salt, made the way the store makes them. */
function credentialsFor(password: string) {
  const passwordSalt = randomBytes(16).toString("base64url");
  return { passwordSalt, passwordHash: scryptSync(password, passwordSalt, 64).toString("base64url") };
}

describe("TeamStore flows that wait on a password hash while the Rust host saves a change", () => {
  it("changes the password on the new data, keeps the Rust change, and hashes nothing twice", async () => {
    const { store, path } = await configured();
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    const saves = rustSavesDuringHashes(store, 1, (host) => {
      host.serverName = "Renamed by Rust";
    });
    await runCauseEffect(store.changePassword(signIn.member.id, PASSWORD, NEXT_PASSWORD));
    hashes.afterHash = undefined;
    // The check of the current password and the hash of the new one; the second try reused both.
    expect(saves()).toBe(1);
    expect(hashes.count).toBe(2);
    expect(store.getIdentity()?.serverName).toBe("Renamed by Rust");
    expect(store.authenticateSession(signIn.sessionToken)).toBeNull();
    await expect(runCauseEffect(store.login("owner.one", PASSWORD))).rejects.toThrow(
      "The username or password is incorrect.",
    );
    await runCauseEffect(store.login("owner.one", NEXT_PASSWORD));
    expect(JSON.parse(await readFile(path, "utf8")).hosts[0].serverName).toBe("Renamed by Rust");
  });

  it("checks the current password again when the change gave the member other credentials", async () => {
    const { store } = await configured();
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    // The same password with another salt (as if the owner had set it again elsewhere).
    const resalted = credentialsFor(PASSWORD);
    rustSavesDuringHashes(store, 1, (host) => Object.assign(owner(host), resalted));
    await runCauseEffect(store.changePassword(signIn.member.id, PASSWORD, NEXT_PASSWORD));
    hashes.afterHash = undefined;
    expect(hashes.count).toBe(3);
    await runCauseEffect(store.login("owner.one", NEXT_PASSWORD));
  });

  it("gives up after three tries when every check meets another change", async () => {
    const { store } = await configured();
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    // Each save gives the owner the same password with another salt, so each try has to check it again.
    const sets = Array.from({ length: 4 }, () => credentialsFor(PASSWORD));
    const saves = rustSavesDuringHashes(store, sets.length, (host) => {
      Object.assign(owner(host), sets[saves() - 1]);
    });
    await expect(runCauseEffect(store.changePassword(signIn.member.id, PASSWORD, NEXT_PASSWORD))).rejects.toThrow(
      CHANGED,
    );
    hashes.afterHash = undefined;
    // Three checks of the current password and one hash of the new one.
    expect(hashes.count).toBe(4);
    await runCauseEffect(store.login("owner.one", PASSWORD));
  });

  it("still refuses when the change made the current password wrong", async () => {
    const { store } = await configured();
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    const other = credentialsFor("set by another device");
    rustSavesDuringHashes(store, 1, (host) => Object.assign(owner(host), other));
    await expect(runCauseEffect(store.changePassword(signIn.member.id, PASSWORD, NEXT_PASSWORD))).rejects.toThrow(
      "The current password is incorrect.",
    );
  });

  it("reports the change when the data is another server's now", async () => {
    const { store } = await configured();
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    rustSavesDuringHashes(store, 1, (host) => {
      host.serverId = "another-server";
    });
    await expect(runCauseEffect(store.changePassword(signIn.member.id, PASSWORD, NEXT_PASSWORD))).rejects.toThrow(
      CHANGED,
    );
    hashes.afterHash = undefined;
    await runCauseEffect(store.login("owner.one", PASSWORD));
  });

  it("signs in on the new data", async () => {
    const { store, path } = await configured();
    rustSavesDuringHashes(store, 1, (host) => {
      host.serverName = "Renamed by Rust";
    });
    const signIn = await runCauseEffect(store.login("owner.one", PASSWORD));
    hashes.afterHash = undefined;
    expect(hashes.count).toBe(1);
    expect(store.authenticateSession(signIn.sessionToken)?.member.username).toBe("owner.one");
    const saved = JSON.parse(await readFile(path, "utf8")).hosts[0];
    expect(saved.serverName).toBe("Renamed by Rust");
    expect(saved.sessions).toHaveLength(1);
  });

  it("joins with an invitation on the new data", async () => {
    const { store, path } = await configured();
    const invite = await runCauseEffect(store.createInvite("member"));
    rustSavesDuringHashes(store, 1, (host) => {
      host.serverName = "Renamed by Rust";
    });
    const joined = await runCauseEffect(store.acceptInvite(invite.token, "member.two", PASSWORD));
    hashes.afterHash = undefined;
    expect(store.authenticateSession(joined.sessionToken)?.member.username).toBe("member.two");
    const saved = JSON.parse(await readFile(path, "utf8")).hosts[0];
    expect(saved.serverName).toBe("Renamed by Rust");
    expect(saved.members.map((member: { username: string }) => member.username)).toEqual(["owner.one", "member.two"]);
  });

  it("does not join when the change took the username", async () => {
    const { store } = await configured();
    const invite = await runCauseEffect(store.createInvite("member"));
    rustSavesDuringHashes(store, 1, (host) => {
      host.members.push({ ...owner(host), id: "taken", username: "member.two", role: "member" });
    });
    await expect(runCauseEffect(store.acceptInvite(invite.token, "member.two", PASSWORD))).rejects.toThrow(
      "This username is already in use.",
    );
  });
});
