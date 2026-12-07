import type { AgentProviderId } from "@codebot/contracts/agent-providers";
import { type AccountUsageWindow, DEFAULT_PROVIDER_ACCOUNT_ID, type PersonPoolRule } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import type { PoolCandidate } from "./provider-account-pool";
import { providerLabel } from "./thread-items";

export interface PersonAccountsSource {
  ownerOf(accountId: string): string | null;
  pendingOwner(provider: AgentProviderId): string | null;
  claimNew(provider: AgentProviderId, accountId: string, owner: string): void;
  personOf(agentId: string): string | null;
  fallback(memberId: string): boolean;
  hasOwnAccount(memberId: string, provider: AgentProviderId): boolean;
  poolOn(memberId: string, provider: AgentProviderId): boolean;
  rule(person: string | null, provider: AgentProviderId): PersonPoolRule | null;
  mayStart(agentId: string): boolean;
}

const NO_PEOPLE: PersonAccountsSource = {
  ownerOf: () => null,
  pendingOwner: () => null,
  claimNew: () => undefined,
  personOf: () => null,
  fallback: () => true,
  hasOwnAccount: () => false,
  poolOn: () => false,
  rule: () => null,
  mayStart: () => true,
};

let source: PersonAccountsSource = NO_PEOPLE;

export function setPersonAccountsSource(next: PersonAccountsSource | null): void {
  source = next ?? NO_PEOPLE;
}

export function personAccounts(): PersonAccountsSource {
  return source;
}

function personOfAgent(agentId: string | undefined): string | null {
  return agentId === undefined ? null : source.personOf(agentId);
}

export function accountAllowed(agentId: string | undefined, accountId: string | undefined): boolean {
  const person = personOfAgent(agentId);
  const owner = !accountId || accountId === DEFAULT_PROVIDER_ACCOUNT_ID ? null : source.ownerOf(accountId);
  if (person === null) return owner === null;
  if (owner !== null) return owner === person;
  return source.fallback(person);
}

export function accountBlock(agentId: string, provider: AgentProviderId, accountId: string | undefined): string | null {
  if (accountAllowed(agentId, accountId)) return null;
  const person = personOfAgent(agentId);
  const owner = !accountId || accountId === DEFAULT_PROVIDER_ACCOUNT_ID ? null : source.ownerOf(accountId);
  if (owner !== null && owner !== person)
    return sourceText("error.host.borrowOtherPersonAccount", { provider: providerLabel(provider) });
  if (person !== null && source.hasOwnAccount(person, provider))
    return sourceText("error.host.borrowUseOwnAccount", { provider: providerLabel(provider) });
  return sourceText("error.host.borrowNoOwnAccount", { provider: providerLabel(provider) });
}

export function personPoolOn(agentId: string | undefined, provider: AgentProviderId): boolean | null {
  const person = personOfAgent(agentId);
  return person === null ? null : source.poolOn(person, provider);
}

export function ownedByPerson(accountId: string): boolean {
  return source.ownerOf(accountId) !== null;
}

function windowsOf(candidate: PoolCandidate): AccountUsageWindow[] {
  return [candidate.reading?.primary, candidate.reading?.secondary].filter(
    (window): window is AccountUsageWindow => window !== null && window !== undefined,
  );
}

export function fitsPoolRule(candidate: PoolCandidate, rule: PersonPoolRule, nowSeconds: number): boolean {
  const windows = windowsOf(candidate);
  if (windows.length === 0) return false;
  const leftEnough = windows.every((window) => {
    const used = window.resetsAt !== null && window.resetsAt <= nowSeconds ? 0 : window.usedPercent;
    return 100 - used > rule.minLeftPercent;
  });
  const resetsSoon = windows.some(
    (window) =>
      window.resetsAt !== null &&
      window.resetsAt > nowSeconds &&
      window.resetsAt - nowSeconds <= rule.resetWithinHours * 3600,
  );
  return leftEnough && resetsSoon;
}

export function ruleCandidates(
  agentId: string | undefined,
  provider: AgentProviderId,
  candidates: readonly PoolCandidate[],
  nowSeconds: number,
): readonly PoolCandidate[] {
  const rule = source.rule(personOfAgent(agentId), provider);
  if (!rule) return candidates;
  const fitting = candidates.filter((candidate) => fitsPoolRule(candidate, rule, nowSeconds));
  return fitting.length > 0 ? fitting : candidates;
}
