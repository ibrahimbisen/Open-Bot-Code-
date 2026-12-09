import { describe, expect, it } from "vitest";
import { type DownloadReporter, type HostDownloadEvent, HostedDownloads } from "./browser-downloads";

const event = (over: Partial<HostDownloadEvent> = {}): HostDownloadEvent => ({
  kind: "download",
  guid: "g1",
  url: "http://127.0.0.1/file.txt",
  filename: "file.txt",
  state: "inProgress",
  received: 0,
  total: 0,
  path: null,
  ...over,
});

function setup(directory: string | null = "/downloads") {
  const log: string[] = [];
  let active = 0;
  const reporter: DownloadReporter = {
    note: (text) => log.push(`note ${text}`),
    stopped: (message) => log.push(`stopped ${message}`),
    completed: (path, bytes) => log.push(`completed ${path} ${bytes}`),
    active: (delta) => {
      active += delta;
      log.push(`active ${delta}`);
    },
  };
  let known = true;
  const downloads = new HostedDownloads({
    reporter: () => (known ? reporter : undefined),
    ...(directory ? { directory } : {}),
  });
  return { downloads, log, active: () => active, forget: () => (known = false) };
}

describe("hosted downloads", () => {
  it("reports start, completion and the shared active count like an Electron download", () => {
    const { downloads, log, active } = setup();
    downloads.handle(event());
    expect(active()).toBe(1);
    downloads.handle(event({ received: 50, total: 100 }));
    downloads.handle(event({ state: "completed", received: 100, total: 100, path: "/downloads/file.txt" }));
    expect(active()).toBe(0);
    expect(log).toEqual([
      "active 1",
      "note started. The file saves at /downloads/file.txt. A later browser tool result says when it is complete.",
      "active -1",
      "completed /downloads/file.txt 100",
    ]);
    expect(downloads.inProgress).toBe(0);
  });

  it("reports a canceled download as failed and frees the slot", () => {
    const { downloads, log, active } = setup();
    downloads.handle(event());
    downloads.handle(event({ state: "canceled" }));
    expect(active()).toBe(0);
    expect(log.at(-1)).toBe("stopped Download failed before the file was complete. Try again.");
  });

  it("never reports a finished download again and ignores unknown guids that did not start", () => {
    const { downloads, log } = setup();
    downloads.handle(event({ guid: "late", state: "completed" }));
    expect(log).toEqual([]);
    downloads.handle(event());
    downloads.handle(event({ state: "completed", path: "/x/file.txt" }));
    const count = log.length;
    downloads.handle(event({ state: "completed", path: "/x/file.txt" }));
    downloads.handle(event({ state: "canceled" }));
    expect(log).toHaveLength(count);
  });

  it("makes a safe file name and works without a download folder", () => {
    const a = setup("/downloads");
    a.downloads.handle(event({ filename: "../../etc/pa:ss?wd" }));
    expect(a.log[1]).toContain("/downloads/pa_ss_wd");
    const b = setup(null);
    b.downloads.handle(event());
    expect(b.log[1]).toBe("note started. A later browser tool result says when it is complete.");
  });

  it("ignores a download that belongs to no known tab", () => {
    const { downloads, log, forget } = setup();
    forget();
    downloads.handle(event());
    expect(log).toEqual([]);
    expect(downloads.inProgress).toBe(0);
  });

  it("counts several downloads at once", () => {
    const { downloads, active } = setup();
    downloads.handle(event({ guid: "a" }));
    downloads.handle(event({ guid: "b" }));
    expect(active()).toBe(2);
    expect(downloads.inProgress).toBe(2);
    downloads.handle(event({ guid: "a", state: "completed", path: "/downloads/file.txt" }));
    expect(downloads.inProgress).toBe(1);
  });
});
