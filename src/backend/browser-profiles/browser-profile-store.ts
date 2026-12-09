import { randomBytes } from "node:crypto";
import { type AvatarHue, isAvatarHue } from "@codebot/contracts/ipc";
import { type DynamicRecord, isDynamicRecord } from "@codebot/contracts/runtime-values";
import type { CodeBotDatabase } from "../codebot-database";
import { browserGoToRust } from "../database/browser-route";
import { databaseRows, requiredNumberColumn, requiredStringColumn } from "../database/database-rows";

export interface BrowserProfileRecord {
  id: string;
  name: string;
  hue: AvatarHue;
}

export class BrowserProfileStore {
  readonly #database: CodeBotDatabase;

  constructor(database: CodeBotDatabase) {
    this.#database = database;
  }

  list(): BrowserProfileRecord[] {
    const rust = browserGoToRust(this.#database);
    if (rust) return databaseRows(rust.call<unknown>("db:browser.profileList")).map(rustProfileRecord);
    return databaseRows(
      this.#database.connection
        .prepare(
          "SELECT profile_id, name, hue FROM browser_profiles ORDER BY name COLLATE NOCASE, created_at, profile_id",
        )
        .all(),
    ).map(profileRecord);
  }

  get(id: string): BrowserProfileRecord | undefined {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      const found = rust.call<unknown>("db:browser.profileGet", { id });
      return isDynamicRecord(found) ? rustProfileRecord(found) : undefined;
    }
    const [row] = databaseRows(
      this.#database.connection
        .prepare("SELECT profile_id, name, hue FROM browser_profiles WHERE profile_id = ?")
        .all(id),
    );
    return row === undefined ? undefined : profileRecord(row);
  }

  create(name: string, hue: AvatarHue): BrowserProfileRecord {
    const id = randomBytes(16).toString("hex");
    const now = new Date().toISOString();
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.profileCreate", { id, name, hue, now });
      return { id, name, hue };
    }
    this.#database.connection
      .prepare("INSERT INTO browser_profiles (profile_id, name, hue, created_at, updated_at) VALUES (?, ?, ?, ?, ?)")
      .run(id, name, hue, now, now);
    return { id, name, hue };
  }

  rename(id: string, name: string): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.profileRename", { id, name, now: new Date().toISOString() });
      return;
    }
    this.#database.connection
      .prepare("UPDATE browser_profiles SET name = ?, updated_at = ? WHERE profile_id = ?")
      .run(name, new Date().toISOString(), id);
  }

  setHue(id: string, hue: AvatarHue): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.profileSetHue", { id, hue, now: new Date().toISOString() });
      return;
    }
    this.#database.connection
      .prepare("UPDATE browser_profiles SET hue = ?, updated_at = ? WHERE profile_id = ?")
      .run(hue, new Date().toISOString(), id);
  }

  delete(id: string): void {
    const rust = browserGoToRust(this.#database);
    if (rust) {
      rust.call<unknown>("db:browser.profileDelete", { id });
      return;
    }
    this.#database.connection.prepare("DELETE FROM browser_profiles WHERE profile_id = ?").run(id);
  }
}

function profileRecord(row: DynamicRecord): BrowserProfileRecord {
  const hue = requiredNumberColumn(row, "hue");
  if (!isAvatarHue(hue)) throw new Error("Invalid browser profile hue.");
  return { id: requiredStringColumn(row, "profile_id"), name: requiredStringColumn(row, "name"), hue };
}

/** A record the Rust endpoints already decoded (`{id, name, hue}`): the same hue check as `profileRecord`. */
function rustProfileRecord(row: DynamicRecord): BrowserProfileRecord {
  const hue = requiredNumberColumn(row, "hue");
  if (!isAvatarHue(hue)) throw new Error("Invalid browser profile hue.");
  return { id: requiredStringColumn(row, "id"), name: requiredStringColumn(row, "name"), hue };
}
