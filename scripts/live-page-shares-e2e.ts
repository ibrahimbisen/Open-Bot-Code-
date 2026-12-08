import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { createServer, type IncomingMessage } from "node:http";
import { join, resolve } from "node:path";
import { type SourceMessages, sourceText } from "@codebot/i18n/source";
import { Effect, Result } from "effect";
import type { CloudSyncRecord } from "../src/main/cloud-sync-store";
import { LivePageShares } from "../src/main/live-pages/live-page-shares";
import {
  parseLivePagePeopleInput,
  parseLivePageShareAddInput,
  parseLivePageShareChangeInput,
  parseLivePageSharesInput,
} from "../src/main/live-pages/live-page-shares-inputs";

const OUT = resolve(import.meta.dirname, "../.codebot-build/live-page-shares-e2e");
const PASSWORD = "e2e-share-password-8b2d";
const SERVER_TEXT = "server text with <b>markup</b>";
const USER = "alex & co+%ü";
const PAGE = "/Notes & plans/100%+ déjà ü.live";
const SHARED_PAGE = "/Shared/read only.live";
const FILES = `/remote.php/dav/files/${encodeURIComponent(USER)}`;
const SHARES = "/ocs/v2.php/apps/files_sharing/api/v1/shares";
const SHAREES = "/ocs/v2.php/apps/files_sharing/api/v1/sharees";
const report: { checks: string[]; passed: boolean; failure?: string } = { checks: [], passed: false };
const check = (name: string, ok: boolean) => {
  assert.ok(ok, name);
  report.checks.push(name);
};

interface FakeShare {
  id: string;
  path: string;
  share_type: number;
  share_with: string | null;
  share_with_displayname: string | null;
  label: string;
  permissions: number;
  uid_owner: string;
  uid_file_owner: string;
  can_edit: boolean;
  can_delete: boolean;
}

type Mode =
  | "normal"
  | "unauthorized"
  | "ocs-unauthorized"
  | "forbidden"
  | "malformed"
  | "wrong-shape"
  | "huge"
  | "redirect"
  | "closed";

const KNOWN_USERS = ["Sam & Co+%ü", "jo", USER];
const server: {
  mode: Mode;
  shares: FakeShare[];
  permissions: Record<string, string>;
  owners: Record<string, string>;
  nextId: number;
  writes: string[];
  redirected: number;
  lastSearch: URLSearchParams;
} = {
  mode: "normal",
  shares: [],
  permissions: { [PAGE]: "RGDNVW", [SHARED_PAGE]: "SG" },
  owners: { [PAGE]: USER, [SHARED_PAGE]: "page owner" },
  nextId: 100,
  writes: [],
  redirected: 0,
  lastSearch: new URLSearchParams(),
};
const expected = `Basic ${Buffer.from(`login:${PASSWORD}`, "utf8").toString("base64")}`;

function fakeShare(over: Partial<FakeShare>): FakeShare {
  return {
    id: String(server.nextId++),
    path: PAGE,
    share_type: 0,
    share_with: "jo",
    share_with_displayname: "Jo",
    label: "",
    permissions: 1,
    uid_owner: USER,
    uid_file_owner: USER,
    can_edit: true,
    can_delete: true,
    ...over,
  };
}

async function bodyOf(request: IncomingMessage): Promise<string> {
  const parts: Buffer[] = [];
  for await (const part of request) parts.push(Buffer.from(part));
  return Buffer.concat(parts).toString("utf8");
}

function escapeXml(text: string): string {
  return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
}

const http = createServer((request, response) => {
  void (async () => {
    const url = new URL(request.url ?? "/", `http://${request.headers.host}`);
    const body = await bodyOf(request);
    const method = request.method ?? "";
    const ocs = (status: number, data: unknown, code = status) => {
      response.writeHead(status, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ ocs: { meta: { statuscode: code, message: SERVER_TEXT }, data } }));
    };
    if (url.pathname === "/elsewhere") {
      server.redirected += 1;
      return ocs(200, []);
    }
    if (server.mode === "unauthorized" || request.headers.authorization !== expected) return ocs(401, [], 997);
    if (server.mode === "redirect") {
      response.writeHead(302, { Location: "/elsewhere" });
      return response.end();
    }
    if (server.mode === "closed") return response.destroy();
    if (method === "PROPFIND" && url.pathname.startsWith(`${FILES}/`)) {
      const path = decodeURIComponent(url.pathname.slice(FILES.length));
      const permissions = server.permissions[path];
      if (permissions === undefined || request.headers.depth !== "0") {
        response.writeHead(404);
        return response.end();
      }
      response.writeHead(207, { "Content-Type": "application/xml" });
      return response.end(
        `<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns"><d:response><d:propstat><d:prop><oc:permissions>${permissions}</oc:permissions><oc:owner-id>${escapeXml(server.owners[path] ?? "")}</oc:owner-id></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>`,
      );
    }
    if (request.headers["ocs-apirequest"] !== "true") return ocs(412, []);
    if (server.mode === "ocs-unauthorized") return ocs(200, [], 997);
    if (server.mode === "forbidden") return ocs(403, []);
    if (server.mode === "wrong-shape") return ocs(200, [{ id: 1 }]);
    if (server.mode === "malformed" || server.mode === "huge") {
      response.writeHead(200, { "Content-Type": "application/json" });
      return response.end(server.mode === "huge" ? "x".repeat(3 * 1024 * 1024) : "{not json");
    }
    if (url.pathname === SHAREES) {
      server.lastSearch = url.searchParams;
      const users = KNOWN_USERS.map((id) => ({ label: `Name ${id}`, value: { shareType: 0, shareWith: id } }));
      return ocs(200, {
        exact: {
          users: users.slice(0, 1),
          groups: [],
          remotes: [{ label: "r", value: { shareType: 6, shareWith: "a@b" } }],
        },
        users: [...users, { label: "Link", value: { shareType: 3, shareWith: "link" } }],
        groups: [{ label: "Team", value: { shareType: 1, shareWith: "team" } }],
        emails: [{ label: "mail", value: { shareType: 4, shareWith: "a@example.com" } }],
      });
    }
    const id = url.pathname.startsWith(`${SHARES}/`) ? url.pathname.slice(SHARES.length + 1) : null;
    if (method !== "GET") server.writes.push(`${method} ${id ?? ""} ${body}`);
    const form = new URLSearchParams(body);
    if (id === null && method === "GET") {
      const path = url.searchParams.get("path") ?? "";
      if (server.permissions[path] === undefined) return ocs(404, []);
      assert.equal(url.searchParams.get("reshares"), "true");
      return ocs(
        200,
        server.shares.filter((share) => share.path === path),
      );
    }
    if (id === null && method === "POST") {
      const group = form.get("shareType") === "1";
      const withId = form.get("shareWith") ?? "";
      if (!group && !KNOWN_USERS.includes(withId)) return ocs(404, []);
      server.shares.push(
        fakeShare({
          path: form.get("path") ?? "",
          share_type: Number(form.get("shareType")),
          share_with: withId,
          share_with_displayname: `Name ${withId}`,
          permissions: Number(form.get("permissions")),
        }),
      );
      return ocs(200, {});
    }
    const share = server.shares.find((entry) => entry.id === id);
    if (!share) return ocs(404, []);
    if (method === "PUT") share.permissions = Number(form.get("permissions"));
    if (method === "DELETE") server.shares = server.shares.filter((entry) => entry !== share);
    return ocs(200, {});
  })();
});

try {
  await new Promise<void>((ready) => http.listen(0, "127.0.0.1", ready));
  const address = http.address();
  assert.ok(address && typeof address === "object");
  const account: CloudSyncRecord = {
    serverUrl: `http://127.0.0.1:${address.port}`,
    loginName: "login",
    userId: USER,
    appPassword: PASSWORD,
  };
  const session: { record: CloudSyncRecord | null; unauthorized: CloudSyncRecord[] } = {
    record: account,
    unauthorized: [],
  };
  const errorTexts: string[] = [];
  const shares = new LivePageShares({
    fetch: (url, init) => fetch(url, init),
    record: () => session.record,
    onUnauthorized: (record) => session.unauthorized.push(record),
  });
  const run = <A>(operation: Effect.Effect<A, unknown>): Promise<A> => Effect.runPromise(operation);
  const fails = async (
    operation: Effect.Effect<unknown, { readonly reason: string; readonly cause: unknown }>,
    reason: string,
    key: Extract<keyof SourceMessages, `error.livePageShare.${string}`>,
  ): Promise<boolean> => {
    const result = await Effect.runPromise(Effect.result(operation));
    if (!Result.isFailure(result)) return false;
    const { cause } = result.failure;
    errorTexts.push(`${String(cause)} ${JSON.stringify(result.failure)} ${cause instanceof Error ? cause.stack : ""}`);
    return result.failure.reason === reason && cause instanceof Error && cause.message === sourceText(key);
  };

  check("an unshared own page has an empty list", (await run(shares.list({ path: PAGE }))).length === 0);

  const people = await run(shares.people({ path: PAGE, query: "a & b+%ü" }));
  check("the search text arrives unchanged", server.lastSearch.get("search") === "a & b+%ü");
  check("the search asks for users and groups only", server.lastSearch.getAll("shareType[]").join() === "0,1");
  check("the search skips the global lookup", server.lastSearch.get("lookup") === "false");
  check(
    "the search has users and groups without the user, duplicates and other kinds",
    people.map(({ target, id }) => `${target}:${id}`).join() === "user:Sam & Co+%ü,user:jo,group:team",
  );

  const added = await run(shares.add({ path: PAGE, target: "user", id: "Sam & Co+%ü", canEdit: false }));
  check("adds a user with view", added.length === 1 && added[0]?.canEdit === false && added[0].canChange);
  check("view is permission 1", server.shares[0]?.permissions === 1 && server.shares[0].path === PAGE);
  check("a special user id arrives unchanged", server.shares[0]?.share_with === "Sam & Co+%ü");
  const team = await run(shares.add({ path: PAGE, target: "group", id: "team", canEdit: true }));
  check("adds a group with edit", team[1]?.kind === "group" && team[1].canEdit && server.shares[1]?.permissions === 3);
  check(
    "refuses a second share with the same person",
    await fails(
      shares.add({ path: PAGE, target: "user", id: "Sam & Co+%ü", canEdit: true }),
      "already-shared",
      "error.livePageShare.alreadyShared",
    ),
  );
  check(
    "refuses a share with the user",
    await fails(
      shares.add({ path: PAGE, target: "user", id: USER, canEdit: true }),
      "already-shared",
      "error.livePageShare.alreadyShared",
    ),
  );
  check(
    "an unknown person has a clear error",
    await fails(
      shares.add({ path: PAGE, target: "user", id: "nobody", canEdit: false }),
      "person-missing",
      "error.livePageShare.personMissing",
    ),
  );
  check(
    "the search skips people who have access",
    (await run(shares.people({ path: PAGE, query: "na" }))).map(({ id }) => id).join() === "jo",
  );

  const firstId = server.shares[0]?.id ?? "";
  const first = server.shares[0];
  assert.ok(first);
  first.permissions = 17;
  const edited = await run(shares.change({ path: PAGE, shareId: firstId, canEdit: true }));
  check("edit keeps the reshare bit", edited[0]?.canEdit === true && first.permissions === 19);
  const writesBefore = server.writes.length;
  await run(shares.change({ path: PAGE, shareId: firstId, canEdit: true }));
  check("an unchanged permission is not sent", server.writes.length === writesBefore);
  await run(shares.change({ path: PAGE, shareId: firstId, canEdit: false }));
  check("view keeps the reshare bit", Number(first.permissions) === 17);

  const foreign = fakeShare({ path: "/other.live" });
  const link = fakeShare({ share_type: 3, share_with: "link-secret-hash", share_with_displayname: "(Shared link)" });
  const mail = fakeShare({ share_type: 4, share_with: "a@example.com", share_with_displayname: null });
  const federated = fakeShare({ share_type: 6, share_with: "a@other.example", permissions: 3 });
  const incoming = fakeShare({ uid_owner: "somebody", uid_file_owner: "somebody", share_with: "jo" });
  const locked = fakeShare({ can_edit: false, share_with: "kim" });
  server.shares.push(foreign, link, mail, federated, incoming, locked);
  const mixed = await run(shares.list({ path: PAGE }));
  const kinds = (id: string) => mixed.find((share) => share.id === id);
  check("a link is a read-only row", kinds(link.id)?.kind === "link" && kinds(link.id)?.canChange === false);
  check("a link shows no secret", !JSON.stringify(mixed).includes("link-secret-hash"));
  check("an email share is a read-only row", kinds(mail.id)?.kind === "email" && !kinds(mail.id)?.canChange);
  check(
    "a federated share is a read-only row",
    kinds(federated.id)?.kind === "other" && !kinds(federated.id)?.canChange,
  );
  const writesBeforeRefusals = server.writes.length;
  for (const id of [link.id, mail.id, federated.id, incoming.id, locked.id]) {
    check(
      `refuses a change of share ${id}`,
      (await fails(
        shares.change({ path: PAGE, shareId: id, canEdit: true }),
        "not-changeable",
        "error.livePageShare.notChangeable",
      )) &&
        (await fails(
          shares.remove({ path: PAGE, shareId: id }),
          "not-changeable",
          "error.livePageShare.notChangeable",
        )),
    );
  }
  check(
    "refuses a share of another path",
    (await fails(
      shares.remove({ path: PAGE, shareId: foreign.id }),
      "share-missing",
      "error.livePageShare.shareMissing",
    )) &&
      (await fails(
        shares.change({ path: PAGE, shareId: foreign.id, canEdit: true }),
        "share-missing",
        "error.livePageShare.shareMissing",
      )),
  );
  check("a refused change sends nothing", server.writes.length === writesBeforeRefusals);

  const removed = await run(shares.remove({ path: PAGE, shareId: firstId }));
  check("removes a share", !removed.some(({ id }) => id === firstId) && !server.shares.includes(first));

  check(
    "a page without reshare shows that it cannot be shared",
    await fails(shares.list({ path: SHARED_PAGE }), "not-allowed", "error.livePageShare.notAllowed"),
  );
  check(
    "a non-owner without reshare cannot search or add",
    (await fails(
      shares.people({ path: SHARED_PAGE, query: "sam" }),
      "not-allowed",
      "error.livePageShare.notAllowed",
    )) &&
      (await fails(
        shares.add({ path: SHARED_PAGE, target: "user", id: "jo", canEdit: false }),
        "not-allowed",
        "error.livePageShare.notAllowed",
      )),
  );
  server.permissions[SHARED_PAGE] = "SRG";
  check(
    "a view-only resharer cannot add edit",
    await fails(
      shares.add({ path: SHARED_PAGE, target: "user", id: "jo", canEdit: true }),
      "edit-not-allowed",
      "error.livePageShare.editNotAllowed",
    ),
  );
  check(
    "a resharer cannot add the owner",
    await fails(
      shares.add({ path: SHARED_PAGE, target: "user", id: "page owner", canEdit: false }),
      "already-shared",
      "error.livePageShare.alreadyShared",
    ),
  );
  const reshared = await run(shares.add({ path: SHARED_PAGE, target: "user", id: "jo", canEdit: false }));
  check("a resharer can add view", reshared[0]?.canEdit === false);
  check(
    "a view-only resharer cannot change to edit",
    await fails(
      shares.change({ path: SHARED_PAGE, shareId: reshared[0]?.id ?? "", canEdit: true }),
      "edit-not-allowed",
      "error.livePageShare.editNotAllowed",
    ),
  );
  check(
    "a missing page has a clear error",
    await fails(shares.list({ path: "/gone.live" }), "page-missing", "error.livePageShare.pageMissing"),
  );

  const modes = [
    ["forbidden", "refused", "error.livePageShare.refused"],
    ["malformed", "unexpected", "error.livePageShare.unexpectedAnswer"],
    ["wrong-shape", "unexpected", "error.livePageShare.unexpectedAnswer"],
    ["huge", "unexpected", "error.livePageShare.unexpectedAnswer"],
    ["redirect", "unreachable", "error.livePageShare.unreachable"],
    ["closed", "unreachable", "error.livePageShare.unreachable"],
  ] as const;
  for (const [mode, reason, key] of modes) {
    server.mode = mode;
    check(`a ${mode} answer fails safely`, await fails(shares.list({ path: PAGE }), reason, key));
  }
  check("never follows a redirect", server.redirected === 0);
  check("no report of a refused sign-in so far", session.unauthorized.length === 0);
  for (const mode of ["unauthorized", "ocs-unauthorized"] as const) {
    server.mode = mode;
    session.unauthorized = [];
    check(
      `${mode} reports the record that was used`,
      (await fails(shares.list({ path: PAGE }), "unauthorized", "error.livePageShare.unauthorized")) &&
        session.unauthorized.length === 1 &&
        session.unauthorized[0] === account,
    );
  }
  server.mode = "normal";
  session.record = null;
  check(
    "signed out has a clear error",
    await fails(shares.list({ path: PAGE }), "signed-out", "error.livePageShare.signedOut"),
  );

  for (const path of [
    "a.live",
    "/a/../b.live",
    "/a//b.live",
    "/./b.live",
    "/a.txt",
    "/a\\b.live",
    "/a\u0000.live",
    5,
  ]) {
    assert.throws(() => parseLivePageSharesInput({ path }));
  }
  for (const shareId of ["", "1/..", "abc", "1".repeat(21), 5]) {
    assert.throws(() => parseLivePageShareChangeInput({ path: PAGE, shareId, canEdit: true }));
  }
  for (const target of ["link", "email", "other", 3]) {
    assert.throws(() => parseLivePageShareAddInput({ path: PAGE, target, id: "x", canEdit: false }));
  }
  assert.throws(() => parseLivePageShareAddInput({ path: PAGE, target: "user", id: "x".repeat(256), canEdit: false }));
  assert.throws(() => parseLivePagePeopleInput({ path: PAGE, query: " a " }));
  check("the decoders refuse bad paths, share ids, kinds and queries", true);
  check("the decoders keep a special path", parseLivePageSharesInput({ path: PAGE }).path === PAGE);

  const created = server.writes.filter((write) => write.startsWith("POST"));
  check(
    "only user and group shares were created",
    created.length > 0 && created.every((write) => /shareType=[01]&/u.test(write)),
  );
  check(
    "no error has the password, the Authorization value or server text",
    errorTexts.length > 20 &&
      errorTexts.every((text) => !text.includes(PASSWORD) && !text.includes(expected) && !text.includes(SERVER_TEXT)),
  );
  report.passed = true;
} catch (error) {
  report.failure = error instanceof Error ? error.message : String(error);
  process.exitCode = 1;
} finally {
  http.closeAllConnections();
  http.close();
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, "report.json"), `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
}
