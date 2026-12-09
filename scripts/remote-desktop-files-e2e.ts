import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { createServer, request as httpRequest, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createCodeBotLogger } from "@codebot/logging";
import { Effect } from "effect";
import { runCauseEffect } from "../src/backend/effect-boundary";
import type { RemoteDesktopRuntimePaths } from "../src/main/remote-desktop-runtime-artifact";
import { type RemoteScreenAuditEvent, RemoteScreenGateway } from "../src/main/remote-screen-gateway";

const logger = createCodeBotLogger("remote-desktop-files-e2e");
const ROOT = resolve(import.meta.dirname, "..");
const OUT = resolve(ROOT, ".codebot-build/remote-desktop-files-e2e");
const CHUNK = 1_048_576;
const UNUSED_PATHS: RemoteDesktopRuntimePaths = {
  sunshine: "/nonexistent/sunshine",
  moonlightWebServer: "/nonexistent/web-server",
  moonlightStreamer: "/nonexistent/streamer",
};
const DISPLAY = { id: "1", label: "Primary display", width: 1920, height: 1080, primary: true };

function listen(server: Server): Promise<number> {
  return new Promise((resolveListen) =>
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      resolveListen(typeof address === "object" && address !== null ? address.port : 0);
    }),
  );
}

const moonlight = createServer((_request, response) => {
  response.writeHead(404);
  response.end();
});
const moonlightPort = await listen(moonlight);
const stateDirectory = await mkdtemp(join(tmpdir(), "codebot-remote-files-e2e-"));
const receiveRoot = join(stateDirectory, "Downloads", "CodeBot Received");
const outside = join(stateDirectory, "outside");
await mkdir(outside, { recursive: true });
await mkdir(receiveRoot, { recursive: true });
let enabled = false;
let hostText = "";
let hostImage: Buffer | null = null;
const currentImage = () => hostImage;
const audit: RemoteScreenAuditEvent[] = [];
const gateway = new RemoteScreenGateway({
  platform: "linux",
  sessionEnvironment: { DISPLAY: ":0" },
  unattended: false,
  runtimePaths: UNUSED_PATHS,
  runtimeStateDirectory: stateDirectory,
  getRuntimeCredentials: () => Effect.succeed({ username: "codebot-e2e", password: "codebot-local-e2e-only" }),
  getDisplays: () => [DISPLAY],
  getIceServers: () => Effect.succeed([]),
  readClipboard: async () => hostText,
  writeClipboard: async (text) => {
    hostText = text;
  },
  readClipboardImage: async () => hostImage,
  writeClipboardImage: async (png) => {
    hostImage = png;
  },
  fileTransfer: { enabled: () => enabled, root: () => receiveRoot },
  audit: (event) => audit.push(event),
  createRuntime: () => ({
    start: () =>
      Effect.succeed({
        authHeader: "x-codebot-e2e",
        baseUrl: `http://127.0.0.1:${moonlightPort}`,
        hostId: 1,
        hostIds: [1, 2, 3, 4],
        desktopAppId: 1,
        displays: [DISPLAY],
        selectedDisplayId: DISPLAY.id,
      }),
    selectDisplay: () => Effect.void,
    stop: () => Effect.void,
  }),
});
const host = createServer((request, response) => {
  const url = new URL(request.url ?? "/", "http://127.0.0.1");
  if (!gateway.handlesHttp(url)) {
    response.writeHead(404);
    response.end();
    return;
  }
  void runCauseEffect(gateway.handleHttp(request, response, url));
});
const hostPort = await listen(host);
const hostOrigin = `http://127.0.0.1:${hostPort}`;

async function newSession(label: string) {
  const session = await runCauseEffect(
    gateway.createSession({
      serverId: "remote-files-e2e",
      memberId: `member-${label}`,
      teamSessionId: `team-session-${label}`,
      teamSessionExpiresAt: new Date(Date.now() + 86_400_000).toISOString(),
      publicHttpBaseUrl: hostOrigin,
    }),
  );
  const authorized = await fetch(`${hostOrigin}/v1/remote-screen/sessions/${session.id}/authorize`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ grant: session.viewerGrant }),
  });
  assert.equal(authorized.status, 204);
  const cookie = (authorized.headers.get("set-cookie") ?? "").split(";")[0] ?? "";
  assert.ok(cookie.startsWith("codebotRemoteViewer="));
  return { id: session.id, cookie };
}

interface Json {
  uploadId?: string;
  chunkBytes?: number;
  receivedBytes?: number;
  finalName?: string;
  skipped?: boolean;
  code?: string;
  enabled?: boolean;
  state?: string;
  version?: number;
  image?: { bytes: number };
  text?: string;
}
interface StartBody {
  name?: string;
  size?: number;
  mtimeMs?: number;
  sha256?: string;
  conflict?: string;
  folderId?: string;
  relPath?: string;
  destination?: string;
}
interface Answer {
  status: number;
  json: Json;
}
type Viewer = { id: string; cookie: string };

function call(
  viewer: Viewer,
  method: string,
  path: string,
  body?: Buffer | string,
  headers: Record<string, string> = {},
): Promise<Answer> {
  return new Promise((done, fail) => {
    const buffer = typeof body === "string" ? Buffer.from(body) : body;
    const request = httpRequest(
      `${hostOrigin}/v1/remote-screen/sessions/${viewer.id}/moonlight/codebot-files/${path}`,
      {
        method,
        headers: {
          cookie: viewer.cookie,
          ...(buffer ? { "Content-Length": String(buffer.length) } : {}),
          ...headers,
        },
      },
      (response) => {
        const chunks: Buffer[] = [];
        response.on("data", (chunk: Buffer) => chunks.push(chunk));
        response.on("end", () => {
          const text = Buffer.concat(chunks).toString("utf8");
          let json: Json = {};
          try {
            json = text ? JSON.parse(text) : {};
          } catch {
            json = { text };
          }
          done({ status: response.statusCode ?? 0, json });
        });
      },
    );
    request.on("error", fail);
    request.end(buffer);
  });
}

function clipboard(viewer: Viewer, method: string, path: string, body?: Buffer, headers: Record<string, string> = {}) {
  return new Promise<{ status: number; body: Buffer }>((done, fail) => {
    const request = httpRequest(
      `${hostOrigin}/v1/remote-screen/sessions/${viewer.id}/moonlight/codebot-clipboard${path}`,
      {
        method,
        headers: { cookie: viewer.cookie, ...(body ? { "Content-Length": String(body.length) } : {}), ...headers },
      },
      (response) => {
        const chunks: Buffer[] = [];
        response.on("data", (chunk: Buffer) => chunks.push(chunk));
        response.on("end", () => done({ status: response.statusCode ?? 0, body: Buffer.concat(chunks) }));
      },
    );
    request.on("error", fail);
    request.end(body);
  });
}

function pngBytes(width: number, height: number, extra: number): Buffer {
  const bytes = Buffer.alloc(33 + extra);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(bytes);
  bytes.writeUInt32BE(13, 8);
  bytes.write("IHDR", 12, "latin1");
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  randomBytes(extra).copy(bytes, 33);
  return bytes;
}

const startUpload = (viewer: Viewer, value: StartBody) =>
  call(viewer, "POST", "uploads", JSON.stringify({ conflict: "rename", ...value }), {
    "Content-Type": "application/json",
  });
const putChunk = (viewer: Viewer, id: unknown, offset: number, chunk: Buffer) =>
  call(viewer, "PUT", `uploads/${String(id)}?offset=${offset}`, chunk, { "Content-Type": "application/octet-stream" });
const finishUpload = (viewer: Viewer, id: unknown) => call(viewer, "POST", `uploads/${String(id)}/finish`);

function cutChunk(viewer: Viewer, id: string, offset: number, chunk: Buffer): Promise<void> {
  return new Promise((done) => {
    const request = httpRequest(
      `${hostOrigin}/v1/remote-screen/sessions/${viewer.id}/moonlight/codebot-files/uploads/${id}?offset=${offset}`,
      {
        method: "PUT",
        headers: {
          cookie: viewer.cookie,
          "Content-Type": "application/octet-stream",
          "Content-Length": String(chunk.length),
        },
      },
    );
    request.on("error", () => undefined);
    request.write(chunk.subarray(0, Math.floor(chunk.length / 2)));
    setTimeout(() => {
      request.destroy();
      setTimeout(done, 150);
    }, 150);
  });
}

async function upload(viewer: Viewer, name: string, data: Buffer, extra: StartBody = {}) {
  const started = await startUpload(viewer, { name, size: data.length, mtimeMs: 1_700_000_000_000, ...extra });
  assert.equal(started.status, 200, JSON.stringify(started.json));
  let offset = Number(started.json.receivedBytes);
  while (offset < data.length) {
    const sent = await putChunk(viewer, started.json.uploadId, offset, data.subarray(offset, offset + CHUNK));
    assert.equal(sent.status, 200);
    offset = Number(sent.json.receivedBytes);
  }
  const done = await finishUpload(viewer, started.json.uploadId);
  assert.equal(done.status, 200, JSON.stringify(done.json));
  return String(done.json.finalName);
}

const sha = (data: Buffer) => createHash("sha256").update(data).digest("hex");
const listRoot = async () => (await readdir(receiveRoot)).sort();

await mkdir(OUT, { recursive: true });
try {
  const viewer = await newSession("a");

  const noCookie = await call({ ...viewer, cookie: "" }, "GET", "config");
  assert.equal(noCookie.status, 401, "A request with no viewer cookie is refused.");
  const crossSite = await call(viewer, "GET", "config", undefined, { "Sec-Fetch-Site": "cross-site" });
  assert.equal(crossSite.status, 403, "A cross-site request is refused.");
  const off = await call(viewer, "GET", "config");
  assert.equal(off.status, 200);
  assert.equal(off.json.enabled, false, "File transfer is off by default.");
  const refused = await startUpload(viewer, { name: "a.txt", size: 1 });
  assert.equal(refused.status, 403);
  assert.equal(refused.json.code, "disabled");
  assert.deepEqual(await listRoot(), [], "Nothing is written while the switch is off.");
  enabled = true;
  const on = await call(viewer, "GET", "config");
  assert.equal(on.json.enabled, true);
  assert.equal(on.json.chunkBytes, CHUNK);

  const big = randomBytes(CHUNK * 2 + 12_345);
  const bigName = await upload(viewer, "big.bin", big);
  assert.equal(bigName, "big.bin");
  assert.equal(sha(await readFile(join(receiveRoot, "big.bin"))), sha(big), "The saved file has the same bytes.");
  assert.equal(Math.floor((await stat(join(receiveRoot, "big.bin"))).mtimeMs / 1000), 1_700_000_000);
  assert.deepEqual(await listRoot(), ["big.bin"], "No partial or note file is left.");
  const empty = await upload(viewer, "empty.txt", Buffer.alloc(0));
  assert.equal(empty, "empty.txt");

  const resumeData = randomBytes(CHUNK * 3 + 99);
  const resumeStart = await startUpload(viewer, { name: "resume.bin", size: resumeData.length, mtimeMs: 5 });
  assert.equal(resumeStart.status, 200);
  const resumeId = String(resumeStart.json.uploadId);
  assert.equal((await putChunk(viewer, resumeId, 0, resumeData.subarray(0, CHUNK))).status, 200);
  await cutChunk(viewer, resumeId, CHUNK, resumeData.subarray(CHUNK, CHUNK * 2));
  const status = await call(viewer, "GET", `uploads/${resumeId}`);
  assert.equal(status.status, 200);
  assert.equal(status.json.receivedBytes, CHUNK, "The cut chunk does not count.");
  const wrongOffset = await putChunk(viewer, resumeId, CHUNK * 2, resumeData.subarray(CHUNK * 2, CHUNK * 3));
  assert.equal(wrongOffset.status, 409);
  assert.equal(wrongOffset.json.code, "offset_mismatch");
  assert.equal(wrongOffset.json.receivedBytes, CHUNK, "The host says the true offset.");
  const again = await startUpload(viewer, { name: "resume.bin", size: resumeData.length, mtimeMs: 5 });
  assert.equal(again.json.uploadId, resumeId, "The same file starts again at the same upload.");
  assert.equal(again.json.receivedBytes, CHUNK);
  let at = CHUNK;
  while (at < resumeData.length) {
    const sent = await putChunk(viewer, resumeId, at, resumeData.subarray(at, at + CHUNK));
    assert.equal(sent.status, 200);
    at = Number(sent.json.receivedBytes);
  }
  const early = await finishUpload(viewer, resumeId);
  assert.equal(early.status, 200);
  assert.equal(sha(await readFile(join(receiveRoot, "resume.bin"))), sha(resumeData), "Resume gives the same bytes.");
  const finishedAgain = await call(viewer, "GET", `uploads/${resumeId}`);
  assert.equal(finishedAgain.json.state, "finished");

  const shortStart = await startUpload(viewer, { name: "short.bin", size: 10 });
  const shortFinish = await finishUpload(viewer, shortStart.json.uploadId);
  assert.equal(shortFinish.status, 409);
  const cancelled = await call(viewer, "DELETE", `uploads/${String(shortStart.json.uploadId)}`);
  assert.equal(cancelled.status, 204);
  assert.ok(!(await listRoot()).some((name) => name.startsWith("short.bin")), "Cancel deletes the partial file.");

  const badNames = [
    "../escape.txt",
    "a/../../escape.txt",
    "..\\escape.txt",
    "/etc/passwd",
    "C:\\Windows\\x.txt",
    "C:x.txt",
    "\\\\server\\share\\x.txt",
    "con.txt",
    "NUL",
    "bad\u0000name.txt",
    "trailing.",
    "space ",
    "x".repeat(300),
    "file.txt.codebot-part",
    ".",
    "..",
    "dir/file.txt",
  ];
  for (const name of badNames) {
    const answer = await startUpload(viewer, { name, size: 1 });
    assert.equal(answer.status, 400, `Name ${JSON.stringify(name.slice(0, 40))} is refused.`);
    assert.equal(answer.json.code, "bad_name");
  }
  for (const relPath of ["../x/y.txt", "Pics/../../y.txt", "/abs/y.txt", "Pics//y.txt", "a/b:c/y.txt"]) {
    const answer = await startUpload(viewer, { name: "y.txt", size: 1, folderId: "drop-bad", relPath });
    assert.equal(answer.status, 400, `Path ${relPath} is refused.`);
  }
  const noFolder = await startUpload(viewer, { name: "y.txt", size: 1, relPath: "Pics/y.txt" });
  assert.equal(noFolder.status, 400, "A path with no folder id is refused.");
  const unknownKey = await startUpload(viewer, { name: "z.txt", size: 1, destination: "/tmp" });
  assert.equal(unknownKey.status, 400, "An unknown field is refused.");
  assert.deepEqual(await readdir(outside), [], "Nothing was written outside the receive folder.");
  assert.ok(!(await listRoot()).some((name) => name.includes("escape")));

  await writeFile(join(outside, "target"), "untouched");
  await symlink(join(outside, "target"), join(receiveRoot, "link.txt.codebot-part"));
  const linked = await upload(viewer, "link.txt", Buffer.from("through a link?"));
  assert.equal(linked, "link (1).txt");
  assert.equal(await readFile(join(outside, "target"), "utf8"), "untouched", "No write goes through a symlink.");
  await symlink(outside, join(receiveRoot, "Evil"));
  const evil = await upload(viewer, "f.txt", Buffer.from("x"), { folderId: "drop-evil", relPath: "Evil/f.txt" });
  assert.equal(evil, "Evil (1)/f.txt", "A dropped folder never goes into an existing symlink.");
  assert.deepEqual(await readdir(outside), ["target"]);

  await writeFile(join(receiveRoot, "report.txt"), "original");
  assert.equal(await upload(viewer, "report.txt", Buffer.from("new one")), "report (1).txt");
  assert.equal(await upload(viewer, "report.txt", Buffer.from("newer one")), "report (2).txt");
  assert.equal(await readFile(join(receiveRoot, "report.txt"), "utf8"), "original");
  assert.equal(await readFile(join(receiveRoot, "report (2).txt"), "utf8"), "newer one");
  const notSame = await startUpload(viewer, { name: "report.txt", size: 8, mtimeMs: 1, conflict: "skip" });
  assert.equal(notSame.json.skipped, undefined, "Skip needs the same size and time.");
  await call(viewer, "DELETE", `uploads/${String(notSame.json.uploadId)}`);
  const sameTime = (await stat(join(receiveRoot, "report.txt"))).mtimeMs;
  const skipped = await startUpload(viewer, { name: "report.txt", size: 8, mtimeMs: sameTime, conflict: "skip" });
  assert.equal(skipped.json.skipped, true, "An identical file is skipped.");

  assert.equal(
    await upload(viewer, "a.txt", Buffer.from("A"), { folderId: "drop-1", relPath: "Pics/a.txt" }),
    "Pics/a.txt",
  );
  assert.equal(
    await upload(viewer, "b.txt", Buffer.from("B"), { folderId: "drop-1", relPath: "Pics/sub/b.txt" }),
    "Pics/sub/b.txt",
  );
  assert.equal(
    await upload(viewer, "a.txt", Buffer.from("A2"), { folderId: "drop-2", relPath: "Pics/a.txt" }),
    "Pics (1)/a.txt",
  );
  assert.equal(await readFile(join(receiveRoot, "Pics", "sub", "b.txt"), "utf8"), "B");

  const huge = await startUpload(viewer, { name: "huge.bin", size: 5 * 1024 ** 3 });
  assert.equal(huge.status, 413);
  assert.equal(huge.json.code, "too_large");
  const small = await startUpload(viewer, { name: "cap.bin", size: CHUNK * 3 });
  const tooBig = await putChunk(viewer, small.json.uploadId, 0, randomBytes(CHUNK + 1));
  assert.equal(tooBig.status, 413, "A chunk over the cap is refused.");
  const overSize = await startUpload(viewer, { name: "cap2.bin", size: 10 });
  const pastEnd = await putChunk(viewer, overSize.json.uploadId, 0, randomBytes(11));
  assert.equal(pastEnd.status, 413, "More bytes than the declared size are refused.");
  const wrongType = await call(viewer, "PUT", `uploads/${String(small.json.uploadId)}?offset=0`, Buffer.from("x"), {
    "Content-Type": "text/plain",
  });
  assert.equal(wrongType.status, 400);

  const other = await newSession("b");
  const foreign = await call(other, "GET", `uploads/${String(small.json.uploadId)}`);
  assert.equal(foreign.status, 404, "An upload belongs to its session.");

  const png = pngBytes(40, 30, 500);
  const pasted = await clipboard(viewer, "POST", "", png, { "Content-Type": "image/png" });
  assert.equal(pasted.status, 204);
  assert.ok(currentImage()?.equals(png), "A pasted PNG reaches the host clipboard.");
  hostImage = null;
  for (const bad of [Buffer.from("this is not a png, only some text"), pngBytes(9000, 10, 10), pngBytes(10, 0, 10)]) {
    assert.equal((await clipboard(viewer, "POST", "", bad, { "Content-Type": "image/png" })).status, 415);
  }
  assert.equal(hostImage, null, "A refused image is never written.");
  assert.equal(
    (await clipboard(viewer, "POST", "", png, { "Content-Type": "image/png", "Sec-Fetch-Site": "cross-site" })).status,
    403,
  );
  const first: Json = JSON.parse((await clipboard(viewer, "GET", "")).body.toString("utf8"));
  await new Promise((resolveWait) => setTimeout(resolveWait, 200));
  const copied = pngBytes(64, 64, 2_000);
  hostImage = copied;
  const change: Json = JSON.parse((await clipboard(viewer, "GET", `?after=${first.version}`)).body.toString("utf8"));
  assert.equal(change.image?.bytes, copied.length, "A new image on the host is offered.");
  const fetched = await clipboard(viewer, "GET", `/image?version=${change.version}`);
  assert.equal(fetched.status, 200);
  assert.ok(fetched.body.equals(copied), "The viewer gets the same PNG.");
  assert.equal((await clipboard(viewer, "GET", `/image?version=${(change.version ?? 0) + 1}`)).status, 404);

  await putChunk(viewer, small.json.uploadId, 0, randomBytes(CHUNK));
  assert.ok((await listRoot()).some((name) => name.endsWith(".codebot-part")));
  await runCauseEffect(gateway.closeSession(viewer.id));
  await runCauseEffect(gateway.closeSession(other.id));
  const leftovers = (await listRoot()).filter(
    (name) => name.includes(".codebot-part") && name !== "link.txt.codebot-part",
  );
  assert.deepEqual(leftovers, [], "No partial file stays after the session.");
  const after = await call(viewer, "GET", "config");
  assert.equal(after.status, 404, "A closed session serves no file route.");

  const text = JSON.stringify(audit);
  assert.ok(audit.some((event) => event.event === "file-upload-start"));
  assert.ok(audit.some((event) => event.event === "file-upload-done"));
  assert.ok(audit.some((event) => event.event === "file-upload-failed"));
  assert.ok(!text.includes("through a link?") && !text.includes("original"));

  const report = { sessionId: viewer.id, saved: await listRoot(), auditEvents: audit.map((event) => event.event) };
  await writeFile(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  logger.info("Remote desktop files E2E passed.", { report: join(OUT, "report.json") });
} finally {
  await runCauseEffect(gateway.stop());
  host.close();
  moonlight.close();
  await rm(stateDirectory, { force: true, recursive: true });
}
