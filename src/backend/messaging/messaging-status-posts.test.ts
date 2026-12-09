import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Schema } from "effect";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { MessagingStatusPosts, type StatusPost } from "./messaging-status-posts";

function post(connectionId: string, messageId: string): StatusPost {
  return {
    connectionId,
    target: { platformChannelId: "C1", replyThreadId: null },
    messageId,
    stopToken: null,
  };
}

function file(posts: Record<string, StatusPost>, stops: Record<string, { connectionId: string }> = {}) {
  const fullStops = Object.fromEntries(
    Object.entries(stops).map(([token, stop]) => [token, { linkId: "l1", authorId: "U1", ...stop }]),
  );
  return `${JSON.stringify({ version: 1, posts, stops: fullStops })}\n`;
}

const FileParts = Schema.Struct({
  posts: Schema.Record(Schema.String, Schema.Unknown),
  stops: Schema.Record(Schema.String, Schema.Unknown),
});
const decodeFileParts = Schema.decodeUnknownSync(FileParts);

/** The keys of a part of a status posts file. */
function keys(path: string, part: "posts" | "stops"): string[] {
  return Object.keys(decodeFileParts(JSON.parse(readFileSync(path, "utf8")))[part]);
}

describe("MessagingStatusPosts", () => {
  let dir = "";
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "status-posts-"));
  });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  it("loads the posts of its connections and tells whether the file has others", () => {
    const path = join(dir, "ts.json");
    writeFileSync(path, file({ "l1:m1": post("c1", "p1"), "l2:m2": post("c2", "p2") }));
    const own = new MessagingStatusPosts(path);
    expect(own.load(new Set(["c1"]))).toBe(true);
    expect([...own.posts.keys()]).toEqual(["l1:m1"]);
    expect(own.restored.has("l1:m1")).toBe(true);
    expect(new MessagingStatusPosts(path).load(new Set(["c1", "c2"]))).toBe(false);
    expect(new MessagingStatusPosts(join(dir, "none.json")).load(new Set(["c1"]))).toBe(false);
    expect(new MessagingStatusPosts(null).load(new Set(["c1"]))).toBe(false);
  });

  it("takes back the posts of its connections from the loop's file and leaves the others there", async () => {
    const path = join(dir, "ts.json");
    const loopPath = join(dir, "loop.json");
    writeFileSync(path, file({ "l1:m1": post("c1", "own") }));
    writeFileSync(
      loopPath,
      file(
        { "l1:m1": post("c1", "loop"), "l1:m3": post("c1", "p3"), "l2:m2": post("c2", "p2") },
        { s1: { connectionId: "c1" }, s2: { connectionId: "c2" } },
      ),
    );
    const own = new MessagingStatusPosts(path);
    own.load(new Set(["c1"]));
    await Effect.runPromise(own.adopt(loopPath, new Set(["c1"])));
    // This file's post wins over the other file's post of the same message.
    expect(own.posts.get("l1:m1")?.messageId).toBe("own");
    expect(own.posts.get("l1:m3")?.messageId).toBe("p3");
    expect(own.restored.has("l1:m3")).toBe(true);
    expect([...own.stops.keys()]).toEqual(["s1"]);
    expect(keys(path, "posts").sort()).toEqual(["l1:m1", "l1:m3"]);
    expect(keys(path, "stops")).toEqual(["s1"]);
    expect(keys(loopPath, "posts")).toEqual(["l2:m2"]);
    expect(keys(loopPath, "stops")).toEqual(["s2"]);
    // Taking the rest removes the other file.
    const other = new MessagingStatusPosts(join(dir, "ts2.json"));
    await Effect.runPromise(other.adopt(loopPath, new Set(["c2"])));
    expect(existsSync(loopPath)).toBe(false);
    expect(keys(join(dir, "ts2.json"), "posts")).toEqual(["l2:m2"]);
  });

  it("changes nothing when the loop's file has none of its posts", async () => {
    const path = join(dir, "ts.json");
    const loopPath = join(dir, "loop.json");
    const own = new MessagingStatusPosts(path);
    await Effect.runPromise(own.adopt(loopPath, new Set(["c1"])));
    expect(existsSync(path)).toBe(false);
    writeFileSync(loopPath, file({ "l2:m2": post("c2", "p2") }));
    await Effect.runPromise(own.adopt(loopPath, new Set(["c1"])));
    expect(existsSync(path)).toBe(false);
    expect(keys(loopPath, "posts")).toEqual(["l2:m2"]);
    // Its own file is never its other file.
    writeFileSync(path, file({ "l1:m1": post("c1", "p1") }));
    await Effect.runPromise(own.adopt(path, new Set(["c1"])));
    expect(own.posts.size).toBe(0);
  });
});
