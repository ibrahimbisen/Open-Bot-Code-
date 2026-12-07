import { ProviderLogo } from "@codebot/brand";
import { agentProviderName } from "@codebot/contracts/agent-providers";
import type {
  ClientAgentSummary,
  CodeBotDesktopApi,
  LeftoverAccount,
  LeftoverOverview,
  LeftoverSettings,
  LeftoverWindow,
} from "@codebot/contracts/ipc";
import { LEFTOVER_LIMITS } from "@codebot/contracts/ipc";
import { LEFTOVER_LIMITS_CAPABILITY } from "@codebot/contracts/team-protocol/leftover-limits-v1";
import { usageTone } from "@codebot/team-client/plan-limits";
import {
  Badge,
  Button,
  Field,
  Heading,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
  SliderField,
  SwitchField,
  Textarea,
} from "@codebot/ui";
import { AccountUsageWindowList } from "@codebot/ui/features/account/AccountUsageDetails";
import { type AccountUsageWindowRow, formatUsageReset } from "@codebot/ui/features/account/account-usage-view";
import { useText } from "@codebot/ui/text";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import { serverSupportsCapability } from "../servers/server-capabilities";
import { useServers } from "../servers/servers-context";

export interface LeftoverPort {
  leftover: CodeBotDesktopApi["leftover"];
  agent: Pick<CodeBotDesktopApi["agent"], "listAgents" | "onScopedEvent">;
}

function leftoverPort(): LeftoverPort {
  return window.codebot;
}

const REFRESH_MS = 5 * 60_000;
const CLOCK_MS = 30_000;

export function LeftoverSection(props: { serverId: string; port?: LeftoverPort }) {
  const { servers } = useServers();
  const supported = createMemo(() =>
    serverSupportsCapability(
      servers().find((server) => server.id === props.serverId),
      LEFTOVER_LIMITS_CAPABILITY,
    ),
  );
  return (
    <Show when={supported()}>
      <LeftoverPanel serverId={props.serverId} port={props.port ?? leftoverPort()} />
    </Show>
  );
}

function LeftoverPanel(props: { serverId: string; port: LeftoverPort }) {
  const text = useText();
  const { t } = text;
  const [overview, setOverview] = createSignal<LeftoverOverview | null>(null);
  const [agents, setAgents] = createSignal<ClientAgentSummary[]>([]);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [prompt, setPrompt] = createSignal("");
  const [agentId, setAgentId] = createSignal<string | null>(null);
  const [now, setNow] = createSignal(Date.now());
  let generation = 0;

  async function load(): Promise<void> {
    const request = ++generation;
    const serverId = props.serverId;
    try {
      const [next, listed] = await Promise.all([
        props.port.leftover.overview(serverId),
        props.port.agent.listAgents(serverId).catch(() => []),
      ]);
      if (request !== generation) return;
      setOverview(next);
      setAgents(listed);
      setError(null);
    } catch (failure) {
      if (request === generation) setError(text.errorMessage(failure, t("usage.leftover.loadFailed")));
    }
  }

  async function run(action: () => Promise<LeftoverOverview>): Promise<boolean> {
    setBusy(true);
    try {
      setOverview(await action());
      setError(null);
      return true;
    } catch (failure) {
      setError(text.errorMessage(failure, t("usage.leftover.saveFailed")));
      return false;
    } finally {
      setBusy(false);
    }
  }

  function save(change: Partial<LeftoverSettings>): void {
    const current = overview()?.settings;
    if (!current) return;
    void run(() => props.port.leftover.saveSettings({ ...current, ...change }, props.serverId));
  }

  createEffect(
    () => props.serverId,
    () => {
      setOverview(null);
      void load();
    },
  );
  onSettled(() => {
    const refresh = window.setInterval(() => void load(), REFRESH_MS);
    const clock = window.setInterval(() => setNow(Date.now()), CLOCK_MS);
    const unsubscribe = props.port.agent.onScopedEvent(({ serverId, event }) => {
      if (serverId === props.serverId && event.type === "leftover-reminder") void load();
    });
    onCleanup(() => {
      generation++;
      window.clearInterval(refresh);
      window.clearInterval(clock);
      unsubscribe();
    });
  });

  const windowRows = (account: LeftoverAccount): AccountUsageWindowRow[] => {
    const row = (label: string, window: LeftoverWindow | null): AccountUsageWindowRow[] =>
      window
        ? [
            {
              label,
              remainingPercent: window.leftPercent,
              tone: usageTone(window.leftPercent),
              durationMins: window.windowMinutes,
              resetsAt: window.resetsAt,
              resetsAtLabel: formatUsageReset(window.resetsAt, text),
            },
          ]
        : [];
    return [
      ...row(t("account.usage.window.fiveHour"), account.fiveHour),
      ...row(t("account.usage.window.weekly"), account.weekly),
    ];
  };
  const agentName = (id: string) => agents().find((agent) => agent.id === id)?.name ?? id;
  const chosenAgent = () => agentId() ?? agents()[0]?.id ?? null;
  const settings = () => overview()?.settings;

  return (
    <SettingsSection
      class="leftover-section"
      title={t("usage.leftover.title")}
      description={t("usage.leftover.description")}
    >
      <Show when={error()}>
        {(message) => (
          <p class="leftover-error" role="alert">
            {message()}
          </p>
        )}
      </Show>
      <Show
        when={overview()}
        fallback={
          <p class="leftover-muted" role="status">
            {t("usage.leftover.loading")}
          </p>
        }
      >
        {(current) => (
          <div class="leftover-grid">
            <ul class="leftover-people" aria-label={t("usage.leftover.people")}>
              <For each={current().people} keyed={(person) => person.personId}>
                {(person) => (
                  <li class="leftover-person">
                    <div class="leftover-person-header">
                      <strong>{person().self ? t("usage.leftover.you") : person().name}</strong>
                      <Show when={person().hidden}>
                        <Badge variant="outline">{t("usage.leftover.hidden")}</Badge>
                      </Show>
                    </div>
                    <Show
                      when={!person().hidden && person().accounts.length > 0}
                      fallback={
                        <Show when={!person().hidden}>
                          <p class="leftover-muted">{t("usage.leftover.noAccounts")}</p>
                        </Show>
                      }
                    >
                      <ul class="leftover-accounts">
                        <For each={person().accounts} keyed={(account) => `${account.provider}:${account.accountId}`}>
                          {(account) => (
                            <li class="leftover-account" data-matches={account().matchesRule ? "" : undefined}>
                              <ProviderLogo provider={account().provider} class="leftover-account-logo" />
                              <span class="leftover-account-name">
                                <strong>{account().label ?? agentProviderName(account().provider)}</strong>
                                <Show when={account().matchesRule}>
                                  <Badge variant="success-light">{t("usage.leftover.useIt")}</Badge>
                                </Show>
                              </span>
                              <AccountUsageWindowList windows={windowRows(account())} now={now()} />
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
            <Show when={settings()}>
              {(own) => (
                <div class="leftover-own">
                  <Heading as="h4" size="sm">
                    {t("usage.leftover.settings.title")}
                  </Heading>
                  <RuleSlider
                    label={t("usage.leftover.settings.minLeft")}
                    value={own().minLeftPercent}
                    range={LEFTOVER_LIMITS.minLeftPercent}
                    disabled={busy()}
                    format={(value) => text.format.percent(value / 100)}
                    onCommit={(value) => save({ minLeftPercent: value })}
                  />
                  <RuleSlider
                    label={t("usage.leftover.settings.resetWithin")}
                    value={own().resetWithinHours}
                    range={LEFTOVER_LIMITS.resetWithinHours}
                    disabled={busy()}
                    format={(value) => t("usage.leftover.settings.hours", { count: value })}
                    onCommit={(value) => save({ resetWithinHours: value })}
                  />
                  <RuleSlider
                    label={t("usage.leftover.settings.floor")}
                    description={t("usage.leftover.settings.floorDescription")}
                    value={own().floorPercent}
                    range={LEFTOVER_LIMITS.floorPercent}
                    disabled={busy()}
                    format={(value) => text.format.percent(value / 100)}
                    onCommit={(value) => save({ floorPercent: value })}
                  />
                  <SwitchField
                    label={t("usage.leftover.settings.auto")}
                    description={t("usage.leftover.settings.autoDescription")}
                    checked={own().jobMode === "auto"}
                    disabled={busy()}
                    onChange={(checked) => save({ jobMode: checked ? "auto" : "ask" })}
                  />
                  <SwitchField
                    label={t("usage.leftover.settings.hide")}
                    description={t("usage.leftover.settings.hideDescription")}
                    checked={own().hidden}
                    disabled={busy()}
                    onChange={(checked) => save({ hidden: checked })}
                  />
                </div>
              )}
            </Show>
            <div class="leftover-jobs">
              <Heading as="h4" size="sm">
                {t("usage.leftover.jobs.title")}
              </Heading>
              <p class="leftover-muted">{t("usage.leftover.jobs.description")}</p>
              <Show
                when={current().jobs.length > 0}
                fallback={<p class="leftover-muted">{t("usage.leftover.jobs.empty")}</p>}
              >
                <ul class="leftover-job-list" aria-label={t("usage.leftover.jobs.title")}>
                  <For each={current().jobs} keyed={(job) => job.id}>
                    {(job) => (
                      <li class="leftover-job">
                        <span class="leftover-job-copy">
                          <span class="leftover-job-prompt">{job().prompt}</span>
                          <span class="leftover-muted">
                            {agentName(job().agentId)} ·{" "}
                            {job().state === "asking"
                              ? t("usage.leftover.jobs.asking")
                              : t("usage.leftover.jobs.waiting")}
                          </span>
                        </span>
                        <Button
                          size="sm"
                          variant={job().state === "asking" ? "default" : "outline"}
                          disabled={busy()}
                          onClick={() =>
                            void run(() => props.port.leftover.startJob({ jobId: job().id }, props.serverId))
                          }
                        >
                          {t("usage.leftover.jobs.start")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy()}
                          onClick={() =>
                            void run(() => props.port.leftover.removeJob({ jobId: job().id }, props.serverId))
                          }
                        >
                          {t("usage.leftover.jobs.remove")}
                        </Button>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
              <form
                class="leftover-job-form"
                onSubmit={(event) => {
                  event.preventDefault();
                  const target = chosenAgent();
                  const text = prompt().trim();
                  if (!target || !text) return;
                  void run(() => props.port.leftover.addJob({ prompt: text, agentId: target }, props.serverId)).then(
                    (added) => {
                      if (added) setPrompt("");
                    },
                  );
                }}
              >
                <Field label={t("usage.leftover.jobs.prompt")}>
                  <Textarea
                    value={prompt()}
                    maxlength={LEFTOVER_LIMITS.prompt}
                    placeholder={t("usage.leftover.jobs.promptPlaceholder")}
                    onValueChange={setPrompt}
                  />
                </Field>
                <div class="leftover-job-form-row">
                  <Select<string>
                    options={agents().map((agent) => agent.id)}
                    value={chosenAgent() ?? undefined}
                    onChange={(value) => {
                      if (value) setAgentId(value);
                    }}
                    itemComponent={(itemProps) => (
                      <SelectItem item={itemProps.item}>{agentName(itemProps.item.rawValue)}</SelectItem>
                    )}
                  >
                    <SelectTrigger size="sm" aria-label={t("usage.leftover.jobs.agent")}>
                      <SelectValue<string>>{(selection) => agentName(selection.selectedOption())}</SelectValue>
                    </SelectTrigger>
                    <SelectContent />
                  </Select>
                  <Button type="submit" size="sm" disabled={busy() || !prompt().trim() || !chosenAgent()}>
                    {t("usage.leftover.jobs.add")}
                  </Button>
                </div>
              </form>
              <Show when={current().started.length > 0}>
                <Heading as="h4" size="sm">
                  {t("usage.leftover.jobs.started")}
                </Heading>
                <ul class="leftover-job-list">
                  <For each={current().started} keyed={(job) => job.id}>
                    {(job) => (
                      <li class="leftover-job">
                        <span class="leftover-job-copy">
                          <span class="leftover-job-prompt">{job().prompt}</span>
                          <span class="leftover-muted">
                            {agentName(job().agentId)} · {agentProviderName(job().provider)} ·{" "}
                            {text.format.date(new Date(job().startedAt), {
                              weekday: "short",
                              hour: "numeric",
                              minute: "2-digit",
                            })}
                          </span>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            </div>
          </div>
        )}
      </Show>
    </SettingsSection>
  );
}

function RuleSlider(props: {
  label: string;
  description?: string;
  value: number;
  range: { minimum: number; maximum: number };
  disabled: boolean;
  format: (value: number) => string;
  onCommit: (value: number) => void;
}) {
  const [draft, setDraft] = createSignal(untrack(() => props.value));
  createEffect(
    () => props.value,
    (value) => {
      setDraft(value);
    },
  );
  return (
    <SliderField
      label={props.label}
      description={props.description}
      value={draft()}
      minValue={props.range.minimum}
      maxValue={props.range.maximum}
      disabled={props.disabled}
      formatValue={props.format}
      onChange={setDraft}
      onChangeEnd={(value) => {
        if (value !== props.value) props.onCommit(value);
      }}
    />
  );
}
