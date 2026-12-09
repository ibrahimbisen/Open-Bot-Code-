// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_BROWSER: the browser profile and proxy stores call the Rust helper only when the switch is on AND
// the TS connection is not inside a transaction. (a) on, outside: calls reach Rust and results and rows equal a
// TS-only copy; (b) on, inside a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) off: nothing
// reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { BrowserProfileStore } from "../../backend/browser-profiles/browser-profile-store";
import { BrowserProxyStore } from "../../backend/browser-profiles/browser-proxy-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setBrowserRust } from "../../backend/database/browser-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();

// Ids and times are random in TS (`randomBytes`, `new Date()`): compare the stored rows by first appearance.
function normalize(value: unknown): unknown {
  const seen = new Map<string, string>();
  const text = JSON.stringify(value ?? null, (_key, item) =>
    item instanceof Uint8Array ? `blob:${Buffer.from(item).toString("hex")}` : item,
  )
    .replace(/\b[0-9a-f]{32}\b/g, (id) => {
      if (!seen.has(id)) seen.set(id, `id${seen.size + 1}`);
      return seen.get(id) ?? id;
    })
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>");
  return JSON.parse(text);
}

describe.skipIf(!existsSync(binary))("browser profile and proxy routing rule (CODEBOT_RUST_DB_BROWSER)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      return helper.call<T>(method, params);
    },
  };

  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-browser-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setBrowserRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_BROWSER: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function work(database: CodeBotDatabase): unknown[] {
    const profiles = new BrowserProfileStore(database);
    const proxies = new BrowserProxyStore(database);
    const bravo = profiles.create("bravo", 30);
    const alpha = profiles.create("Alpha", 0);
    profiles.rename(bravo.id, "Zed");
    profiles.setHue(bravo.id, 320);
    const password = new Uint8Array([255, 0, 128, 1]);
    const first = proxies.create({ scheme: "socks5", host: "Beta.example", port: 1080, username: "user", password });
    const second = proxies.create({
      scheme: "http",
      host: "alpha.example",
      port: 8080,
      username: null,
      password: null,
    });
    const computer = proxies.ensureComputer("member-1");
    const again = proxies.ensureComputer("member-1");
    proxies.update(second, { scheme: "https", host: "alpha.example", port: 8443, username: "u2", password: null });
    proxies.assign(bravo.id, first);
    proxies.assign(alpha.id, second);
    proxies.assign(alpha.id, first);
    const errors = [
      () => profiles.create("bad", 7 as never),
      () => proxies.create({ scheme: "http", host: "h", port: 1, username: null, password: new Uint8Array([1]) }),
      () => proxies.assign("missing", first),
    ].map((run) => {
      try {
        run();
        return "no error";
      } catch (caught) {
        return (caught as Error).message;
      }
    });
    const seen = [
      profiles.list(),
      profiles.get(bravo.id),
      profiles.get("missing"),
      proxies.list(),
      proxies.get(first),
      proxies.get("missing"),
      proxies.password(first),
      proxies.password(second),
      proxies.password("missing"),
      [...proxies.assignments()],
      proxies.proxyOfProfile(alpha.id),
      proxies.proxyOfProfile("missing"),
    ];
    proxies.assign(bravo.id, null);
    proxies.delete(first);
    profiles.delete(alpha.id);
    return [bravo.name, computer, again, errors, seen, profiles.list(), proxies.list(), [...proxies.assignments()]];
  }

  function rows(database: CodeBotDatabase): unknown {
    const read = (sql: string) => normalize(database.connection.prepare(sql).all());
    return [
      read("SELECT * FROM browser_profiles ORDER BY name"),
      read("SELECT * FROM browser_proxies ORDER BY kind, host"),
      read("SELECT * FROM browser_profile_proxies ORDER BY profile_id"),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setBrowserRust(null);
      const expected = work(ts);
      setBrowserRust(rust);
      const actual = work(rs);
      for (const method of [
        "profileList",
        "profileGet",
        "profileCreate",
        "profileRename",
        "profileSetHue",
        "profileDelete",
        "proxyList",
        "proxyGet",
        "proxyEnsureComputer",
        "proxyPassword",
        "proxyAssignments",
        "proxyOfProfile",
        "proxyCreate",
        "proxyUpdate",
        "proxyDelete",
        "proxyAssign",
      ])
        expect(calls).toContain(`db:browser.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(rows(rs)).toEqual(rows(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const profiles = new BrowserProfileStore(database);
      setBrowserRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          profiles.create("inside", 0);
          expect(profiles.list()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(profiles.list()).toEqual([]);
      expect(calls).toEqual(["db:browser.profileList"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setBrowserRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
