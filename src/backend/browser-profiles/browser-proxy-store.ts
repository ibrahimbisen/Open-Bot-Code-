import { randomBytes } from "node:crypto";
import { BROWSER_PROXY_SCHEMES, type BrowserProxyScheme } from "@codebot/contracts/ipc";
import { type DynamicRecord, isDynamicRecord, isString } from "@codebot/contracts/runtime-values";
import type { CodeBotDatabase } from "../codebot-database";
import { browserGoToRust } from "../database/browser-route";
import {
  checkedColumn,
  databaseRows,
  optionalStringColumn,
  requiredNumberColumn,
  requiredStringColumn,
} from "../database/database-rows";

export interface BrowserProxyAddressRecord {
  kind: "address";
  id: string;
  scheme: BrowserProxyScheme;
  host: string;
  port: number;
  username: string | null;
  hasPassword: boolean;
}

export interface BrowserProxyComputerRecord {
  kind: "computer";
  id: string;
  memberId: string;
}

export type BrowserProxyRecord = BrowserProxyAddressRecord | BrowserProxyComputerRecord;

export type BrowserProxyConnection =
  | {
      kind: "address";
      proxyId: string;
      scheme: BrowserProxyScheme;
      host: string;
      port: number;
      username: string | null;
      password: string | null;
    }
  | { kind: "computer"; proxyId: string; memberId: string };

export interface BrowserProxyRow {
  scheme: BrowserProxyScheme;
  host: string;
  port: number;
  username: string | null;
  password: Uint8Array | null;
}

export class BrowserProxyStore {
  readonly #database: CodeBotDatabase;

  constructor(database: CodeBotDatabase) {
    this.#database = database;
  }

  list(): BrowserProxyRecord[] {
    const rust = browserGoToRust(this.#database);
    if (rust) return databaseRows(rust.call<unknown>("db:browser.proxyList")).map(rustProxyRecord);
    return databaseRows(
      this.#database.connection
        .prepare(
          `SELECT ${RECORD_COLUMNS} FROM browser_proxies
           ORDER BY kind, host COLLATE NOCASE, port, created_at, proxy_id`,
        )
        .all(),
    ).map(proxyRecord);
  }

  get(id: string): BrowserProxyRecord | undefined {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const found = rust.call<unknown>("db:browser.proxyGet", { id });
      return isDynamicRecord(found) ? rustProxyRecord(found) : undefined;
    }
    const [row] = databaseRows(
      this.#database.connection.prepare(`SELECT ${RECORD_COLUMNS} FROM browser_proxies WHERE proxy_id = ?`).all(id),
    );
    return row === undefined ? undefined : proxyRecord(row);
  }

  ensureComputer(memberId: string): BrowserProxyComputerRecord {
    const now = new Date().toISOString();
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const record = rustProxyRecord(
        databaseRowOf(
          rust.call<unknown>("db:browser.proxyEnsureComputer", { id: randomBytes(16).toString("hex"), memberId, now }),
        ),
      );
      if (record.kind !== "computer") throw new Error("The computer proxy was not saved.");
      return record;
    }
    this.#database.connection
      .prepare(
        `INSERT INTO browser_proxies (proxy_id, kind, member_id, created_at, updated_at)
         VALUES (?, 'computer', ?, ?, ?)
         ON CONFLICT(member_id) WHERE kind = 'computer' DO NOTHING`,
      )
      .run(randomBytes(16).toString("hex"), memberId, now, now);
    const row = this.#database.connection
      .prepare("SELECT proxy_id FROM browser_proxies WHERE kind = 'computer' AND member_id = ?")
      .get(memberId);
    const id = row?.proxy_id;
    if (typeof id !== "string") throw new Error("The computer proxy was not saved.");
    return { kind: "computer", id, memberId };
  }

  password(id: string): Uint8Array | null {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const encoded = rust.call<unknown>("db:browser.proxyPassword", { id });
      return isString(encoded) ? new Uint8Array(Buffer.from(encoded, "base64")) : null;
    }
    const row = this.#database.connection.prepare("SELECT password FROM browser_proxies WHERE proxy_id = ?").get(id);
    const value = row?.password;
    return value instanceof Uint8Array ? value : null;
  }

  assignments(): Map<string, string> {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const assigned = rust.call<unknown>("db:browser.proxyAssignments");
      if (!isDynamicRecord(assigned)) throw new Error("Invalid proxy assignments.");
      return new Map(Object.entries(assigned).map(([profileId, proxyId]) => [profileId, requiredString(proxyId)]));
    }
    return new Map(
      databaseRows(
        this.#database.connection.prepare("SELECT profile_id, proxy_id FROM browser_profile_proxies").all(),
      ).map((row) => [requiredStringColumn(row, "profile_id"), requiredStringColumn(row, "proxy_id")]),
    );
  }

  proxyOfProfile(profileId: string): string | undefined {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const proxyId = rust.call<unknown>("db:browser.proxyOfProfile", { profileId });
      return isString(proxyId) ? proxyId : undefined;
    }
    const row = this.#database.connection
      .prepare("SELECT proxy_id FROM browser_profile_proxies WHERE profile_id = ?")
      .get(profileId);
    const value = row?.proxy_id;
    return typeof value === "string" ? value : undefined;
  }

  create(row: BrowserProxyRow): string {
    const id = randomBytes(16).toString("hex");
    const now = new Date().toISOString();
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.proxyCreate", { id, now, ...rustRow(row) });
      return id;
    }
    this.#database.connection
      .prepare(
        `INSERT INTO browser_proxies (proxy_id, scheme, host, port, username, password, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(id, row.scheme, row.host, row.port, row.username, row.password, now, now);
    return id;
  }

  update(id: string, row: BrowserProxyRow): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.proxyUpdate", { id, now: new Date().toISOString(), ...rustRow(row) });
      return;
    }
    this.#database.connection
      .prepare(
        `UPDATE browser_proxies SET scheme = ?, host = ?, port = ?, username = ?, password = ?, updated_at = ?
         WHERE proxy_id = ? AND kind = 'address'`,
      )
      .run(row.scheme, row.host, row.port, row.username, row.password, new Date().toISOString(), id);
  }

  delete(id: string): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.proxyDelete", { id });
      return;
    }
    this.#database.connection.prepare("DELETE FROM browser_proxies WHERE proxy_id = ?").run(id);
  }

  assign(profileId: string, proxyId: string | null): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.proxyAssign", { profileId, proxyId });
      return;
    }
    if (proxyId === null) {
      this.#database.connection.prepare("DELETE FROM browser_profile_proxies WHERE profile_id = ?").run(profileId);
      return;
    }
    this.#database.connection
      .prepare(
        `INSERT INTO browser_profile_proxies (profile_id, proxy_id) VALUES (?, ?)
         ON CONFLICT(profile_id) DO UPDATE SET proxy_id = excluded.proxy_id`,
      )
      .run(profileId, proxyId);
  }
}

const RECORD_COLUMNS = "proxy_id, kind, scheme, host, port, username, password IS NOT NULL AS has_password, member_id";
const KINDS = ["address", "computer"] as const;

function proxyRecord(row: DynamicRecord): BrowserProxyRecord {
  if (checkedColumn(row, "kind", KINDS) === "computer")
    return {
      kind: "computer",
      id: requiredStringColumn(row, "proxy_id"),
      memberId: requiredStringColumn(row, "member_id"),
    };
  return {
    kind: "address",
    id: requiredStringColumn(row, "proxy_id"),
    scheme: checkedColumn(row, "scheme", BROWSER_PROXY_SCHEMES),
    host: requiredStringColumn(row, "host"),
    port: requiredNumberColumn(row, "port"),
    username: optionalStringColumn(row, "username"),
    hasPassword: requiredNumberColumn(row, "has_password") === 1,
  };
}

/** A record the Rust endpoints already decoded: the same checks as `proxyRecord`. */
function rustProxyRecord(row: DynamicRecord): BrowserProxyRecord {
  if (checkedColumn(row, "kind", KINDS) === "computer")
    return { kind: "computer", id: requiredStringColumn(row, "id"), memberId: requiredStringColumn(row, "memberId") };
  return {
    kind: "address",
    id: requiredStringColumn(row, "id"),
    scheme: checkedColumn(row, "scheme", BROWSER_PROXY_SCHEMES),
    host: requiredStringColumn(row, "host"),
    port: requiredNumberColumn(row, "port"),
    username: optionalStringColumn(row, "username"),
    hasPassword: row.hasPassword === true,
  };
}

function databaseRowOf(value: unknown): DynamicRecord {
  if (!isDynamicRecord(value)) throw new Error("Invalid proxy record.");
  return value;
}

function requiredString(value: unknown): string {
  if (!isString(value)) throw new Error("Invalid proxy assignment.");
  return value;
}

/** The password travels as base64 text; it is already encrypted by the caller. */
function rustRow(row: BrowserProxyRow): Record<string, string | number | null> {
  return {
    scheme: row.scheme,
    host: row.host,
    port: row.port,
    username: row.username,
    password: row.password === null ? null : Buffer.from(row.password).toString("base64"),
  };
}
