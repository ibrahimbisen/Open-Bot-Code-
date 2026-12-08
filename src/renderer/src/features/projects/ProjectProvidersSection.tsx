import { agentProviderName } from "@codebot/contracts/agent-providers";
import {
  type AgentProviderId,
  type AgentProviderStatus,
  EMPTY_PROJECT_PROVIDER_USE,
  type ProjectDetail,
  type ProjectProviderChoice,
  type ProjectProviderUse,
  projectAccountOn,
  projectProviderOn,
} from "@codebot/contracts/ipc";
import { Alert, AlertContent, AlertDescription, AlertIcon, Checkbox, Field, NativeSelect, OctagonX } from "@codebot/ui";
import { providerAccountName } from "@codebot/ui/components/provider-accounts";
import { useText } from "@codebot/ui/text";
import { createSignal, For, Show } from "solid-js";
import { useAgents } from "../agents/agents-context";
import { projectRuntimeBlock } from "./project-provider-use";
import { useProjects } from "./projects-context";

type ChoiceValue = ProjectProviderChoice | "app";

function withChoice(use: ProjectProviderUse, provider: AgentProviderId, choice: ChoiceValue): ProjectProviderUse {
  const { [provider]: _previous, ...providers } = use.providers;
  return { ...use, providers: choice === "app" ? providers : { ...providers, [provider]: choice } };
}

function withAccount(
  use: ProjectProviderUse,
  provider: AgentProviderId,
  accountId: string,
  on: boolean,
): ProjectProviderUse {
  const off = (use.offAccounts[provider] ?? []).filter((id) => id !== accountId);
  if (!on) off.push(accountId);
  const { [provider]: _previous, ...offAccounts } = use.offAccounts;
  return { ...use, offAccounts: off.length > 0 ? { ...offAccounts, [provider]: off } : offAccounts };
}

export function ProjectProvidersSection(props: { projectId: string; detail: ProjectDetail | undefined }) {
  const { t, errorMessage } = useText();
  const projects = useProjects();
  const agents = useAgents();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const use = (): ProjectProviderUse => projects.project(props.projectId)?.providerUse ?? EMPTY_PROJECT_PROVIDER_USE;
  const rows = () =>
    (agents.agentStatus().providers ?? []).filter(
      (row) =>
        row.id !== "acp" &&
        (row.state !== "not-installed" || row.off === true || use().providers[row.id] !== undefined),
    );

  async function save(next: ProjectProviderUse): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await projects.setProviderUse(props.projectId, next);
    } catch (cause) {
      setError(errorMessage(cause, t("project.settings.failed")));
    } finally {
      setBusy(false);
    }
  }

  const blockedAgents = () => {
    const project = projects.project(props.projectId);
    if (!project) return [];
    return (props.detail?.agents ?? []).filter(
      (agent) => projectRuntimeBlock(agents.agentStatus(), project, agent.runtime) !== null,
    );
  };

  return (
    <div class="project-dialog-form">
      <p class="project-providers-hint">{t("project.providers.hint")}</p>
      <ul class="project-provider-list">
        <For each={rows()}>
          {(row) => <ProviderRow row={row} use={use()} busy={busy()} onChange={(next) => void save(next)} />}
        </For>
      </ul>
      <Show when={blockedAgents().length > 0}>
        <Alert tone="warning" role="status" report={false}>
          <AlertContent>
            <AlertDescription>
              {t("project.providers.agentsBlocked", {
                agents: blockedAgents()
                  .map((agent) => agent.name)
                  .join(", "),
              })}
            </AlertDescription>
          </AlertContent>
        </Alert>
      </Show>
      <Show when={error()}>
        {(message) => (
          <Alert tone="danger" role="alert">
            <AlertIcon>
              <OctagonX />
            </AlertIcon>
            <AlertContent>
              <AlertDescription>{message()}</AlertDescription>
            </AlertContent>
          </Alert>
        )}
      </Show>
    </div>
  );
}

function ProviderRow(props: {
  row: AgentProviderStatus;
  use: ProjectProviderUse;
  busy: boolean;
  onChange: (next: ProjectProviderUse) => void;
}) {
  const { t } = useText();
  const name = () => agentProviderName(props.row.id);
  const appOn = () => props.row.off !== true;
  const choice = (): ChoiceValue => props.use.providers[props.row.id] ?? "app";
  const on = () => projectProviderOn(props.use, props.row.id, appOn());
  const accounts = () => props.row.accounts ?? [];
  const accountsOn = () => accounts().filter((account) => projectAccountOn(props.use, props.row.id, account.id));
  return (
    <li class="project-provider-item">
      <Field label={name()} htmlFor={`project-provider-${props.row.id}`}>
        <NativeSelect
          id={`project-provider-${props.row.id}`}
          size="sm"
          value={choice()}
          disabled={props.busy}
          onChange={(event) => {
            const value = event.currentTarget.value;
            const next: ChoiceValue = value === "on" || value === "off" ? value : "app";
            props.onChange(withChoice(props.use, props.row.id, next));
          }}
        >
          <option value="app">{t(appOn() ? "project.providers.appOn" : "project.providers.appOff")}</option>
          <option value="on">{t("project.providers.on")}</option>
          <option value="off">{t("project.providers.off")}</option>
        </NativeSelect>
      </Field>
      <Show when={on() && accounts().length > 1}>
        <fieldset class="project-provider-accounts" aria-label={t("project.providers.accounts", { provider: name() })}>
          <For each={accounts()}>
            {(account) => {
              const accountOn = () => projectAccountOn(props.use, props.row.id, account.id);
              const label = () => providerAccountName(t, accounts(), account.id);
              const id = `project-provider-${props.row.id}-${account.id}`;
              return (
                <span class="project-provider-account">
                  <Checkbox
                    id={id}
                    checked={accountOn()}
                    disabled={props.busy || (accountOn() && accountsOn().length <= 1)}
                    onChange={(event) =>
                      props.onChange(withAccount(props.use, props.row.id, account.id, event.currentTarget.checked))
                    }
                  />
                  <label for={id}>{label()}</label>
                </span>
              );
            }}
          </For>
        </fieldset>
      </Show>
    </li>
  );
}
