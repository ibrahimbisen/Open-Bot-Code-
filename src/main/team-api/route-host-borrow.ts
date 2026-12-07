import {
  canAdministerServer,
  decodeHostBorrowSettings,
  type HostBorrowAccountInput,
  type HostBorrowSettings,
  type PersonPoolInput,
  parseHostBorrowAccountInput,
  parsePersonPoolInput,
} from "@codebot/contracts/ipc";
import { HOST_BORROW_CAPABILITY, HOST_BORROW_ROUTES } from "@codebot/contracts/team-protocol/host-borrow-v1";
import { PROVIDER_ACCOUNT_RELAY_V2_PROVIDERS } from "@codebot/contracts/team-protocol/provider-account-relay-v2";
import { sourceText } from "@codebot/i18n/source";
import { redactText } from "@codebot/logging";
import { runCauseEffect } from "../../backend/effect-boundary";
import type { HostBorrowService } from "../host-borrow-service";
import { parseProviderId } from "../ipc/app-inputs";
import type { TeamApiSignInRelay } from "./dependencies";
import { HttpError } from "./http-error";
import type { RouteOutcome, TeamApiRequestContext } from "./request-context";
import { readJson, requireAdmin, stringField } from "./request-helpers";

export type TeamApiHostBorrow = Pick<
  HostBorrowService,
  | "status"
  | "setPool"
  | "beginSignIn"
  | "endSignIn"
  | "removeAccount"
  | "overview"
  | "setSettings"
  | "stopAll"
  | "isBorrowableFor"
>;

const ROUTES: ReadonlySet<string> = new Set(Object.values(HOST_BORROW_ROUTES));

function parse<A>(decode: (value: unknown) => A, value: unknown): A {
  try {
    return decode(value);
  } catch {
    throw new HttpError(400, sourceText("error.host.borrowInvalid"));
  }
}

async function run<A>(operation: () => Promise<A>): Promise<A> {
  try {
    return await operation();
  } catch (error) {
    if (error instanceof HttpError) throw error;
    throw new HttpError(
      409,
      redactText(error instanceof Error ? error.message : sourceText("error.host.borrowInvalid")),
    );
  }
}

export async function routeHostBorrow(
  context: TeamApiRequestContext,
  borrow: TeamApiHostBorrow | undefined,
  relay: Pick<TeamApiSignInRelay, "startProviderAccount"> | undefined,
): Promise<RouteOutcome> {
  const { method, url, capabilities, member, request, sessionId, json } = context;
  if (method !== "POST" || !ROUTES.has(url.pathname)) return "unmatched";
  if (!borrow || !capabilities.has(HOST_BORROW_CAPABILITY))
    throw new HttpError(400, sourceText("error.host.borrowUnsupported"));
  const body = await readJson(request);
  switch (url.pathname) {
    case HOST_BORROW_ROUTES.status:
      return json(200, borrow.status(member));
    case HOST_BORROW_ROUTES.pool: {
      const input: PersonPoolInput = parse(parsePersonPoolInput, body);
      parse(parseProviderId, input.provider);
      return json(200, await run(() => runCauseEffect(borrow.setPool(member, input))));
    }
    case HOST_BORROW_ROUTES.signIn: {
      if (canAdministerServer(member.role)) throw new HttpError(403, sourceText("error.host.borrowAdminUsesProviders"));
      const provider = PROVIDER_ACCOUNT_RELAY_V2_PROVIDERS.find((id) => id === stringField(body, "provider"));
      if (!relay || !provider) throw new HttpError(400, sourceText("error.team.signInRelayUnsupported"));
      borrow.beginSignIn(member.id, provider);
      try {
        return json(
          200,
          await run(() => runCauseEffect(relay.startProviderAccount(member.id, provider, null, sessionId))),
        );
      } catch (error) {
        borrow.endSignIn(member.id);
        throw error;
      }
    }
    case HOST_BORROW_ROUTES.remove: {
      const input: HostBorrowAccountInput = parse(parseHostBorrowAccountInput, body);
      const provider = parse(parseProviderId, input.provider);
      return json(200, await run(() => runCauseEffect(borrow.removeAccount(member, provider, input.accountId))));
    }
    case HOST_BORROW_ROUTES.overview:
      requireAdmin(member);
      return json(200, borrow.overview());
    case HOST_BORROW_ROUTES.update: {
      requireAdmin(member);
      const settings: HostBorrowSettings = parse(decodeHostBorrowSettings, body);
      return json(200, await run(() => runCauseEffect(borrow.setSettings(settings))));
    }
    case HOST_BORROW_ROUTES.stopAll:
      requireAdmin(member);
      return json(200, await run(() => runCauseEffect(borrow.stopAll())));
  }
  return "unmatched";
}
