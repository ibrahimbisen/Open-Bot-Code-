import {
  type AgentProviderId,
  agentProviderDescriptor,
  type CodeBotDesktopApi,
  type HostBorrowMember,
  type HostBorrowMode,
  type HostBorrowOverview,
  type HostBorrowReason,
  type HostBorrowSettings,
  type HostBorrowStatus,
  isAgentProvider,
  PERSON_POOL_RULE_DEFAULT,
} from "@codebot/contracts/ipc";
import type { AppTextKey } from "@codebot/i18n";
import {
  Alert,
  AlertActions,
  AlertContent,
  AlertDescription,
  AlertTitle,
  Button,
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemGroup,
  ItemTitle,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
  Switch,
} from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createEffect, createSignal, For, onSettled, Show, untrack } from "solid-js";

export type ServerSharingCalls = CodeBotDesktopApi["hostBorrow"];
export type ServerSharingSignIn = Pick<
  CodeBotDesktopApi["providerAdmin"],
  "startOwnAccountRelaySignIn" | "relaySignInStatus" | "openRelaySignIn" | "cancelRelaySignIn"
>;

const MODES: HostBorrowMode[] = ["always", "idle", "never"];
const MODE_LABEL = {
  always: "server.sharing.modeAlways",
  idle: "server.sharing.modeIdle",
  never: "server.sharing.modeNever",
} as const satisfies Record<HostBorrowMode, AppTextKey>;
const REASON_TEXT = {
  allowed: "server.sharing.reasonAllowed",
  "owner-active": "server.sharing.reasonOwnerActive",
  "outside-hours": "server.sharing.reasonOutsideHours",
  never: "server.sharing.reasonNever",
  paused: "server.sharing.reasonPaused",
} as const satisfies Record<HostBorrowReason, AppTextKey>;
const IDLE_CHOICES = ["5", "10", "15", "30", "60"] as const;
const HOUR_CHOICES = Array.from({ length: 24 }, (_, hour) => `${hour}`);
const OWN_PROVIDERS: AgentProviderId[] = ["claude", "codex"];
const POLL_MS = 15_000;

function providerName(provider: string): string {
  return isAgentProvider(provider) ? agentProviderDescriptor(provider).displayName : provider;
}

function hourLabel(hour: number): string {
  return `${String(hour).padStart(2, "0")}:00`;
}

export function ServerSharingPanel(props: {
  serverId: string;
  admin: boolean;
  disabled: boolean;
  menuMount: HTMLElement | undefined;
  run: (key: string, action: () => Promise<void>) => Promise<boolean>;
  calls?: ServerSharingCalls;
  signIn?: ServerSharingSignIn;
}) {
  const { t, errorMessage } = useText();
  const calls = (): ServerSharingCalls => props.calls ?? window.codebot.hostBorrow;
  const signIn = (): ServerSharingSignIn => props.signIn ?? window.codebot.providerAdmin;
  const [overview, setOverview] = createSignal<HostBorrowOverview | null>(null);
  const [status, setStatus] = createSignal<HostBorrowStatus | null>(null);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [signingIn, setSigningIn] = createSignal<AgentProviderId | null>(null);
  const [signInError, setSignInError] = createSignal<string | null>(null);

  function load(serverId: string, admin: boolean): void {
    const request = admin ? untrack(calls).getOverview(serverId) : untrack(calls).getStatus(serverId);
    request.then(
      (next) => {
        if (untrack(() => props.serverId) !== serverId) return;
        if ("members" in next) setOverview(next);
        else setStatus(next);
        setLoadError(null);
      },
      (error: unknown) => setLoadError(errorMessage(error, t("server.sharing.loadFailed"))),
    );
  }

  createEffect(
    () => ({ serverId: props.serverId, admin: props.admin }),
    ({ serverId, admin }) => {
      setOverview(null);
      setStatus(null);
      load(serverId, admin);
    },
  );

  onSettled(() => {
    const timer = window.setInterval(
      () =>
        load(
          untrack(() => props.serverId),
          untrack(() => props.admin),
        ),
      POLL_MS,
    );
    return () => window.clearInterval(timer);
  });

  function saveSettings(change: Partial<HostBorrowSettings>): void {
    const current = overview()?.settings;
    if (!current) return;
    const serverId = props.serverId;
    void props.run("sharing", async () => {
      setOverview(await calls().setSettings({ ...current, ...change }, serverId));
    });
  }

  function setFallback(member: HostBorrowMember, allowed: boolean): void {
    const current = overview()?.settings;
    if (!current) return;
    const fallback = allowed
      ? [...new Set([...current.fallback, member.memberId])]
      : current.fallback.filter((id) => id !== member.memberId);
    saveSettings({ fallback });
  }

  function stopAll(): void {
    const serverId = props.serverId;
    void props.run("sharingStop", async () => {
      await calls().stopAll(serverId);
      load(serverId, true);
    });
  }

  function setPool(provider: AgentProviderId, enabled: boolean, rule: boolean): void {
    const serverId = props.serverId;
    void props.run("sharingPool", async () => {
      setStatus(
        await calls().setPool({ provider, enabled, rule: rule ? { ...PERSON_POOL_RULE_DEFAULT } : null }, serverId),
      );
    });
  }

  function removeAccount(provider: string, accountId: string): void {
    const serverId = props.serverId;
    void props.run("sharingRemove", async () => {
      setStatus(await calls().removeAccount({ provider, accountId }, serverId));
    });
  }

  async function followSignIn(provider: AgentProviderId, serverId: string): Promise<void> {
    let opened = false;
    for (;;) {
      const progress = await signIn().relaySignInStatus(provider, serverId);
      if (progress.result) {
        setSignInError(progress.result.error);
        return;
      }
      if (progress.page && !opened) {
        opened = true;
        await signIn().openRelaySignIn(provider, serverId);
      }
      await new Promise((resolve) => window.setTimeout(resolve, 1_000));
    }
  }

  function startSignIn(provider: AgentProviderId): void {
    const serverId = props.serverId;
    setSignInError(null);
    setSigningIn(provider);
    void signIn()
      .startOwnAccountRelaySignIn(provider, serverId)
      .then(() => followSignIn(provider, serverId))
      .catch((error: unknown) => setSignInError(errorMessage(error, t("server.sharing.signInFailed"))))
      .finally(() => {
        setSigningIn(null);
        load(serverId, false);
      });
  }

  const memberLine = (member: HostBorrowMember) => {
    const providers = [...new Set(member.accounts.map((account) => providerName(account.provider)))];
    const accounts = providers.length
      ? t("server.sharing.memberAccounts", { providers: providers.join(", ") })
      : t("server.sharing.memberNoAccounts");
    return `${t("server.sharing.memberWorking", { count: member.runningAgentIds.length })} · ${accounts}`;
  };

  const ownAccounts = (provider: AgentProviderId) =>
    status()?.accounts.filter((account) => account.provider === provider) ?? [];
  const pool = (provider: AgentProviderId) => status()?.pools.find((entry) => entry.provider === provider);

  return (
    <>
      <Show when={props.admin}>
        <Show when={overview()?.ruleChosen === false && (overview()?.members.length ?? 0) > 0 ? overview() : null}>
          {(current) => (
            <Alert tone="neutral" role="status" class="server-sharing-new-rule">
              <AlertContent>
                <AlertTitle>{t("server.sharing.newRuleTitle")}</AlertTitle>
                <AlertDescription>
                  {t("server.sharing.newRuleDescription", { count: current().settings.idleMinutes })}
                </AlertDescription>
              </AlertContent>
              <AlertActions>
                <Button size="sm" variant="outline" disabled={props.disabled} onClick={() => saveSettings({})}>
                  {t("server.sharing.newRuleKeep")}
                </Button>
              </AlertActions>
            </Alert>
          )}
        </Show>
        <SettingsSection title={t("server.sharing.ruleTitle")}>
          <ItemGroup class="settings-modal-card">
            <Item>
              <ItemContent>
                <ItemTitle id="server-sharing-mode-label">{t("server.sharing.mode")}</ItemTitle>
                <ItemDescription>
                  {loadError() ??
                    (overview()
                      ? t(REASON_TEXT[overview()?.reason ?? "allowed"])
                      : t("server.sharing.modeDescription"))}
                </ItemDescription>
              </ItemContent>
              <Show when={overview()}>
                {(current) => (
                  <ItemActions>
                    <Select<HostBorrowMode>
                      class="settings-modal-select"
                      options={MODES}
                      value={current().settings.mode}
                      disabled={props.disabled}
                      placement="bottom-end"
                      onChange={(mode) => {
                        if (mode) saveSettings({ mode });
                      }}
                      itemComponent={(item) => (
                        <SelectItem item={item.item}>{t(MODE_LABEL[item.item.rawValue])}</SelectItem>
                      )}
                    >
                      <SelectTrigger size="sm" aria-labelledby="server-sharing-mode-label">
                        <SelectValue<HostBorrowMode>>{() => t(MODE_LABEL[current().settings.mode])}</SelectValue>
                      </SelectTrigger>
                      <SelectContent mount={props.menuMount} />
                    </Select>
                  </ItemActions>
                )}
              </Show>
            </Item>
            <Show when={overview()?.settings.mode === "idle" ? overview() : null}>
              {(current) => (
                <Item>
                  <ItemContent>
                    <ItemTitle id="server-sharing-idle-label">{t("server.sharing.idleMinutes")}</ItemTitle>
                    <ItemDescription>{t("server.sharing.idleMinutesDescription")}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Select<string>
                      class="settings-modal-select"
                      options={[...IDLE_CHOICES]}
                      value={`${current().settings.idleMinutes}`}
                      disabled={props.disabled}
                      placement="bottom-end"
                      onChange={(minutes) => {
                        if (minutes) saveSettings({ idleMinutes: Number(minutes) });
                      }}
                      itemComponent={(item) => (
                        <SelectItem item={item.item}>
                          {t("server.sharing.minutes", { count: Number(item.item.rawValue) })}
                        </SelectItem>
                      )}
                    >
                      <SelectTrigger size="sm" aria-labelledby="server-sharing-idle-label">
                        <SelectValue<string>>
                          {() => t("server.sharing.minutes", { count: current().settings.idleMinutes })}
                        </SelectValue>
                      </SelectTrigger>
                      <SelectContent mount={props.menuMount} />
                    </Select>
                  </ItemActions>
                </Item>
              )}
            </Show>
            <Show when={overview()?.settings.mode === "never" ? null : overview()}>
              {(current) => (
                <Item>
                  <ItemContent>
                    <ItemTitle id="server-sharing-hours-label">{t("server.sharing.hours")}</ItemTitle>
                    <ItemDescription>{t("server.sharing.hoursDescription")}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Show when={current().settings.hours}>
                      {(hours) => (
                        <>
                          <Select<string>
                            class="settings-modal-select"
                            options={HOUR_CHOICES}
                            value={`${Math.floor(hours().start / 60)}`}
                            disabled={props.disabled}
                            placement="bottom-end"
                            onChange={(hour) => {
                              if (hour && Number(hour) * 60 !== hours().end)
                                saveSettings({ hours: { start: Number(hour) * 60, end: hours().end } });
                            }}
                            itemComponent={(item) => (
                              <SelectItem item={item.item}>{hourLabel(Number(item.item.rawValue))}</SelectItem>
                            )}
                          >
                            <SelectTrigger size="sm" aria-label={t("server.sharing.hoursFrom")}>
                              <SelectValue<string>>{() => hourLabel(Math.floor(hours().start / 60))}</SelectValue>
                            </SelectTrigger>
                            <SelectContent mount={props.menuMount} />
                          </Select>
                          <Select<string>
                            class="settings-modal-select"
                            options={HOUR_CHOICES}
                            value={`${Math.floor(hours().end / 60)}`}
                            disabled={props.disabled}
                            placement="bottom-end"
                            onChange={(hour) => {
                              if (hour && Number(hour) * 60 !== hours().start)
                                saveSettings({ hours: { start: hours().start, end: Number(hour) * 60 } });
                            }}
                            itemComponent={(item) => (
                              <SelectItem item={item.item}>{hourLabel(Number(item.item.rawValue))}</SelectItem>
                            )}
                          >
                            <SelectTrigger size="sm" aria-label={t("server.sharing.hoursTo")}>
                              <SelectValue<string>>{() => hourLabel(Math.floor(hours().end / 60))}</SelectValue>
                            </SelectTrigger>
                            <SelectContent mount={props.menuMount} />
                          </Select>
                        </>
                      )}
                    </Show>
                    <Switch
                      checked={current().settings.hours !== null}
                      disabled={props.disabled}
                      onChange={(on) => saveSettings({ hours: on ? { start: 18 * 60, end: 8 * 60 } : null })}
                      aria-labelledby="server-sharing-hours-label"
                    />
                  </ItemActions>
                </Item>
              )}
            </Show>
          </ItemGroup>
        </SettingsSection>
        <SettingsSection title={t("server.sharing.membersTitle")}>
          <ItemGroup class="settings-modal-card">
            <For
              each={overview()?.members ?? []}
              fallback={
                <Item>
                  <ItemContent>
                    <ItemDescription>{t("server.sharing.noMembers")}</ItemDescription>
                  </ItemContent>
                </Item>
              }
            >
              {(member) => (
                <Item>
                  <ItemContent>
                    <ItemTitle>{member.name}</ItemTitle>
                    <ItemDescription>{memberLine(member)}</ItemDescription>
                  </ItemContent>
                  <ItemActions>
                    <Switch
                      checked={member.fallback}
                      disabled={props.disabled}
                      onChange={(allowed) => setFallback(member, allowed)}
                      aria-label={t("server.sharing.fallback", { name: member.name })}
                    />
                  </ItemActions>
                </Item>
              )}
            </For>
            <Item>
              <ItemContent>
                <ItemTitle>{t("server.sharing.stopAll")}</ItemTitle>
                <ItemDescription>{t("server.sharing.stopAllDescription")}</ItemDescription>
              </ItemContent>
              <ItemActions>
                <Button
                  type="button"
                  size="sm"
                  variant="destructive"
                  disabled={props.disabled || !overview()}
                  onClick={stopAll}
                >
                  {t("server.sharing.stopAll")}
                </Button>
              </ItemActions>
            </Item>
          </ItemGroup>
        </SettingsSection>
      </Show>
      <Show when={!props.admin}>
        <SettingsSection title={t("server.sharing.computerTitle")}>
          <ItemGroup class="settings-modal-card">
            <Item>
              <ItemContent>
                <ItemTitle>{t(MODE_LABEL[status()?.mode ?? "always"])}</ItemTitle>
                <ItemDescription>{loadError() ?? t(REASON_TEXT[status()?.reason ?? "allowed"])}</ItemDescription>
              </ItemContent>
            </Item>
            <Item>
              <ItemContent>
                <ItemDescription>
                  {t(status()?.fallback ? "server.sharing.fallbackOn" : "server.sharing.fallbackOff")}
                </ItemDescription>
              </ItemContent>
            </Item>
          </ItemGroup>
        </SettingsSection>
        <SettingsSection title={t("server.sharing.myAccountsTitle")}>
          <ItemGroup class="settings-modal-card">
            <For each={OWN_PROVIDERS}>
              {(provider) => (
                <>
                  <Item>
                    <ItemContent>
                      <ItemTitle>{providerName(provider)}</ItemTitle>
                      <ItemDescription>
                        {signingIn() === provider
                          ? t("server.sharing.signingIn")
                          : t("server.sharing.accountCount", { count: ownAccounts(provider).length })}
                      </ItemDescription>
                    </ItemContent>
                    <ItemActions>
                      <Show when={ownAccounts(provider)[0]}>
                        {(account) => (
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            disabled={props.disabled || signingIn() !== null}
                            onClick={() => removeAccount(account().provider, account().accountId)}
                          >
                            {t("server.sharing.remove")}
                          </Button>
                        )}
                      </Show>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        disabled={props.disabled || signingIn() !== null}
                        onClick={() => startSignIn(provider)}
                      >
                        {t("server.sharing.signIn")}
                      </Button>
                    </ItemActions>
                  </Item>
                  <Show when={ownAccounts(provider).length > 1}>
                    <Item>
                      <ItemContent>
                        <ItemTitle id={`server-sharing-pool-${provider}`}>{t("server.sharing.rotate")}</ItemTitle>
                        <ItemDescription>{t("server.sharing.rotateDescription")}</ItemDescription>
                      </ItemContent>
                      <ItemActions>
                        <Switch
                          checked={pool(provider)?.enabled === true}
                          disabled={props.disabled}
                          onChange={(on) => setPool(provider, on, pool(provider)?.rule !== null && on)}
                          aria-labelledby={`server-sharing-pool-${provider}`}
                        />
                      </ItemActions>
                    </Item>
                    <Show when={pool(provider)?.enabled}>
                      <Item>
                        <ItemContent>
                          <ItemTitle id={`server-sharing-rule-${provider}`}>{t("server.sharing.rule")}</ItemTitle>
                          <ItemDescription>{t("server.sharing.ruleDescription")}</ItemDescription>
                        </ItemContent>
                        <ItemActions>
                          <Switch
                            checked={Boolean(pool(provider)?.rule)}
                            disabled={props.disabled}
                            onChange={(on) => setPool(provider, true, on)}
                            aria-labelledby={`server-sharing-rule-${provider}`}
                          />
                        </ItemActions>
                      </Item>
                    </Show>
                  </Show>
                </>
              )}
            </For>
            <Show when={signInError()}>
              {(error) => (
                <Item>
                  <ItemContent>
                    <ItemDescription>{error()}</ItemDescription>
                  </ItemContent>
                </Item>
              )}
            </Show>
          </ItemGroup>
        </SettingsSection>
      </Show>
    </>
  );
}
