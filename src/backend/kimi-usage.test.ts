import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterEach, describe, expect, it, vi } from "vitest";
import { readKimiUsage } from "./kimi-usage";

const USAGE = {
  limits: [
    {
      window: { duration: 300, timeUnit: "TIME_UNIT_MINUTE" },
      detail: { limit: "100", used: "2", remaining: "98", resetTime: "2026-12-01T19:25:30Z" },
    },
  ],
};

async function kimiHome(baseUrl: string): Promise<string> {
  const home = await mkdtemp(join(tmpdir(), "kimi-usage-"));
  await mkdir(join(home, "credentials"));
  await writeFile(
    join(home, "config.toml"),
    `[providers."managed:kimi-code"]\nbase_url = "${baseUrl}"\n\n[providers."managed:kimi-code".oauth]\nkey = "oauth/kimi-code"\n`,
  );
  await writeFile(
    join(home, "credentials", "kimi-code.json"),
    JSON.stringify({ access_token: "token", expires_at: Date.now() / 1000 + 3600 }),
  );
  return home;
}

const homes: string[] = [];
afterEach(async () => {
  vi.unstubAllGlobals();
  await Promise.all(homes.splice(0).map((home) => rm(home, { recursive: true, force: true })));
});

describe("readKimiUsage", () => {
  it("reads usage at the default address when the saved address refuses the request", async () => {
    const home = await kimiHome("https://api.kimi.ai/coding/v1");
    homes.push(home);
    const fetchMock = vi.fn(async (url: string) =>
      url.startsWith("https://api.kimi.ai/")
        ? new Response("blocked", { status: 403 })
        : new Response(JSON.stringify(USAGE), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetchMock);
    const result = await Effect.runPromise(readKimiUsage(false, { KIMI_CODE_HOME: home }));
    expect(fetchMock.mock.calls.map(([url]) => url)).toEqual([
      "https://api.kimi.ai/coding/v1/usages",
      "https://api.kimi.com/coding/v1/usages",
    ]);
    expect(result.rateLimits).not.toBeNull();
  });

  it("asks only the default address when the sign-in uses it", async () => {
    const home = await kimiHome("https://api.kimi.com/coding/v1");
    homes.push(home);
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(USAGE), { status: 200 }));
    vi.stubGlobal("fetch", fetchMock);
    const result = await Effect.runPromise(readKimiUsage(false, { KIMI_CODE_HOME: home }));
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(result.rateLimits).not.toBeNull();
  });
});
