// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are JSON from the Rust helper; the typed wrappers name the shape the fixtures pin.
// biome-ignore-all lint/plugin: the request method is generic JSON in and out, like RustBridgeClient.request.
import { type ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

/** Off by default. Set CODEBOT_RUST_CATALOG=1 to use the Rust skills, plugin catalog, memory and password-manager code (crate codebot-catalog). */
export function rustCatalogEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  const value = env.CODEBOT_RUST_CATALOG?.trim().toLowerCase();
  return value === "1" || value === "true" || value === "on";
}

export function resolveCatalogProbeBinary(env: NodeJS.ProcessEnv = process.env): string {
  if (env.CODEBOT_CATALOG_PROBE_BIN) return env.CODEBOT_CATALOG_PROBE_BIN;
  const name = process.platform === "win32" ? "catalog-probe.exe" : "catalog-probe";
  const resources = (process as { resourcesPath?: string }).resourcesPath;
  const candidates = [
    ...(resources ? [join(resources, "bin", name)] : []),
    ...(env.CARGO_TARGET_DIR
      ? [join(env.CARGO_TARGET_DIR, "release", name), join(env.CARGO_TARGET_DIR, "debug", name)]
      : []),
    join(process.cwd(), "target", "release", name),
    join(process.cwd(), "target", "debug", name),
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? name;
}

export class RustCatalogError extends Error {
  constructor(
    readonly code: number,
    message: string,
  ) {
    super(message);
  }
}

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
}

/**
 * Long-lived `catalog-probe` child. Same request and reply shapes as the `catalog:*` conformance fixtures.
 * Once the methods are registered in `codebot-core`, `RustBridgeClient.request` replaces this class.
 */
export class RustCatalogClient {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, Pending>();
  #nextId = 1;
  #closed = false;

  constructor(binary = resolveCatalogProbeBinary()) {
    this.#child = spawn(binary, [], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
    this.#child.stdin.on("error", () => {});
    this.#child.stderr.resume();
    createInterface({ input: this.#child.stdout }).on("line", (line) => this.#onLine(line));
    const fail = () => {
      this.#closed = true;
      for (const [, pending] of this.#pending) pending.reject(new Error("The catalog helper stopped."));
      this.#pending.clear();
    };
    this.#child.once("exit", fail);
    this.#child.once("error", fail);
  }

  request(method: `catalog:${string}`, params: unknown): Promise<unknown> {
    if (this.#closed) return Promise.reject(new Error("The catalog helper is not running."));
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#child.stdin.write(`${JSON.stringify({ id, method, params })}\n`);
    });
  }

  stop(): void {
    this.#closed = true;
    this.#child.kill();
  }

  #onLine(line: string): void {
    let message: { id?: number; result?: unknown; error?: { code: number; message: string } };
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    const pending = message.id === undefined ? undefined : this.#pending.get(message.id);
    if (!pending || message.id === undefined) return;
    this.#pending.delete(message.id);
    if (message.error) pending.reject(new RustCatalogError(message.error.code, message.error.message));
    else pending.resolve(message.result);
  }
}

export type SkillFrontmatterResult = {
  description?: string;
  problem?: "frontmatterMissing" | "frontmatterInvalid" | "descriptionLength" | "nameMismatch";
};
export interface SkillPreviewResult {
  name: string;
  description: string;
  slug: string;
  files: string[];
}

/** Typed wrappers for the methods the app is most likely to switch first. */
export function catalogApi(client: Pick<RustCatalogClient, "request">) {
  return {
    skillFrontmatter: (text: string, slug: string) =>
      client.request("catalog:skills.frontmatter", { text, slug }) as Promise<SkillFrontmatterResult>,
    inspectSkillMarkdown: (markdown: string) =>
      client.request("catalog:skills.inspectMarkdown", { markdown }) as Promise<SkillPreviewResult>,
    inspectSkillArchive: (bytes: Uint8Array) =>
      client.request("catalog:skills.inspectArchive", {
        base64: Buffer.from(bytes).toString("base64"),
      }) as Promise<SkillPreviewResult>,
    isUnsafeArchivePath: (name: string) => client.request("catalog:skills.unsafePath", { name }) as Promise<boolean>,
    normalizeMemorySite: (value: string) =>
      client.request("catalog:memory.normalizeSite", { value }) as Promise<string | null>,
    memorySitesForHost: (value: string) =>
      client.request("catalog:memory.sitesForHost", { value }) as Promise<string[]>,
    websiteMatchesOrigin: (website: { url: string; autofill: "anywhere" | "exact" | "never" }, origin: string) =>
      client.request("catalog:password.websiteMatches", { website, origin }) as Promise<boolean>,
    allowedSignInPage: (url: string | null, hosts: readonly string[]) =>
      client.request("catalog:password.signInPage", { url, hosts }) as Promise<string | null>,
  };
}
