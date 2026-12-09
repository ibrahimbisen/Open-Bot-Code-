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
    activeCount: () => active,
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

  describe("limits (4 active, 2 GiB, cancel)", () => {
    const TOO_LARGE = "Download stopped: the file is larger than 2 GiB.";
    const GIB = 1024 * 1024 * 1024;
    function limited(extra: { secret?: boolean } = {}) {
      const log: string[] = [];
      let active = 0;
      const canceled: string[] = [];
      const reporter: DownloadReporter = {
        note: (text) => log.push(`note ${text}`),
        stopped: (message) => log.push(`stopped ${message}`),
        completed: (path, bytes) => log.push(`completed ${path} ${bytes}`),
        active: (delta) => {
          active += delta;
        },
        activeCount: () => active,
      };
      const downloads = new HostedDownloads({
        reporter: () => (extra.secret ? "refuse" : reporter),
        directory: "/downloads",
        limits: { maxActive: 4, maxBytes: 2 * GIB, tooLarge: TOO_LARGE },
        cancel: (guid) => {
          canceled.push(guid);
          return Promise.resolve();
        },
      });
      return { downloads, log, canceled, active: () => active };
    }

    it("refuses the fifth active download with the TS text and cancels it", () => {
      const { downloads, log, canceled, active } = limited();
      for (const guid of ["a", "b", "c", "d"]) downloads.handle(event({ guid }));
      expect(active()).toBe(4);
      downloads.handle(event({ guid: "e" }));
      expect(canceled).toEqual(["e"]);
      expect(active()).toBe(4);
      expect(log.at(-1)).toBe(
        "stopped Download refused: 4 downloads are already in progress. No file was saved. Try again when one is done.",
      );
      // The host's canceled event of the refused download reports nothing more.
      const count = log.length;
      downloads.handle(event({ guid: "e", state: "canceled" }));
      expect(log).toHaveLength(count);
      downloads.handle(event({ guid: "a", state: "completed", path: "/downloads/file.txt" }));
      downloads.handle(event({ guid: "f" }));
      expect(canceled).toEqual(["e"]);
      expect(active()).toBe(4);
    });

    it("refuses a file larger than 2 GiB at the start and cancels a file that grows past it", () => {
      const { downloads, log, canceled, active } = limited();
      downloads.handle(event({ guid: "big", total: 2 * GIB + 1 }));
      expect(canceled).toEqual(["big"]);
      expect(log).toEqual([`stopped ${TOO_LARGE}`]);
      expect(active()).toBe(0);
      downloads.handle(event({ guid: "grow" }));
      expect(active()).toBe(1);
      downloads.handle(event({ guid: "grow", received: GIB, total: 0 }));
      expect(canceled).toEqual(["big"]);
      downloads.handle(event({ guid: "grow", received: 2 * GIB + 1, total: 0 }));
      expect(canceled).toEqual(["big", "grow"]);
      expect(active()).toBe(0);
      expect(log.at(-1)).toBe(`stopped ${TOO_LARGE}`);
      const count = log.length;
      downloads.handle(event({ guid: "grow", state: "canceled" }));
      expect(log).toHaveLength(count);
      expect(active()).toBe(0);
    });

    it("drops a download silently while a secret is being typed in the tab", () => {
      const { downloads, log, canceled, active } = limited({ secret: true });
      downloads.handle(event({ guid: "s" }));
      expect(canceled).toEqual(["s"]);
      expect(log).toEqual([]);
      expect(active()).toBe(0);
    });
  });
});
