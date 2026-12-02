import { describe, expect, it } from "vitest";
import { livePageRequestKind, reachesPublicNetwork } from "./live-page-network";

const answers = new Map([
  ["public.example", ["93.184.216.34"]],
  ["private.example", ["192.168.1.5"]],
  ["mixed.example", ["93.184.216.34", "10.0.0.1"]],
]);
const lookup = async (hostname: string) => answers.get(hostname) ?? Promise.reject(new Error("No answer."));

describe("live page network policy", () => {
  it("allows only inline and network addresses", () => {
    expect(["data:text/plain,a", "blob:codebot-live://x/1"].map(livePageRequestKind)).toEqual(["inline", "inline"]);
    expect(["https://a.example", "wss://a.example"].map(livePageRequestKind)).toEqual(["network", "network"]);
    expect(
      ["file:///etc/hosts", "codebot-app://app/", "codebot-attachment://a/b", "ftp://a.example", "not a url"].map(
        livePageRequestKind,
      ),
    ).toEqual(["other", "other", "other", "other", "other"]);
  });

  it.each([
    "http://127.0.0.1:8080/",
    "http://2130706433/",
    "http://0x7f.1/",
    "http://localhost/",
    "http://localhost./",
    "http://app.localhost/",
    "http://printer.local/",
    "http://[::1]/",
    "http://[::ffff:127.0.0.1]/",
    "http://[fe80::1]/",
    "http://[fd00::1]/",
    "http://169.254.169.254/latest/meta-data/",
    "http://10.1.2.3/",
    "http://172.16.0.1/",
    "http://192.168.0.1/",
    "http://100.64.0.1/",
    "wss://192.168.0.1/",
    "https://private.example/",
    "https://mixed.example/",
    "https://unknown.example/",
  ])("refuses %s", async (address) => {
    expect(await reachesPublicNetwork(address, lookup)).toBe(false);
  });

  it.each(["https://public.example/a", "https://93.184.216.34/", "https://[2606:4700::1111]/"])(
    "allows %s",
    async (address) => {
      expect(await reachesPublicNetwork(address, lookup)).toBe(true);
    },
  );
});
