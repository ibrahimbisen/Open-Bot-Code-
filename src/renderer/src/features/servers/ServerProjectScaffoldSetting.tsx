import {
  type CodeBotDesktopApi,
  PROJECT_FILE_MAP_PATH,
  PROJECT_TEMPLATE_FOLDER_MAX_LENGTH,
  type ProjectScaffoldSetting,
} from "@codebot/contracts/ipc";
import { Input, Item, ItemActions, ItemContent, ItemDescription, ItemTitle, Switch } from "@codebot/ui";
import { useText } from "@codebot/ui/text";
import { createEffect, createSignal, Show, untrack } from "solid-js";

export type HostProjectScaffoldCalls = Pick<
  CodeBotDesktopApi["hostAdmin"],
  "getProjectScaffold" | "setProjectScaffold"
>;

export interface ServerProjectScaffoldOptions {
  calls?: HostProjectScaffoldCalls;
}

const lastSettings = new Map<string, ProjectScaffoldSetting>();

export function ServerProjectScaffoldSetting(
  props: ServerProjectScaffoldOptions & {
    serverId: string;
    disabled: boolean;
    run: (key: string, action: () => Promise<void>) => Promise<boolean>;
  },
) {
  const { t, errorMessage } = useText();
  const calls = (): HostProjectScaffoldCalls => props.calls ?? window.codebot.hostAdmin;
  const [settings, setSettings] = createSignal<ProjectScaffoldSetting | null>(null);
  const [folder, setFolder] = createSignal("");
  const [loadError, setLoadError] = createSignal<string | null>(null);
  let generation = 0;

  function show(next: ProjectScaffoldSetting): void {
    setSettings(next);
    setFolder(next.templateFolder);
  }

  createEffect(
    () => props.serverId,
    (serverId) => {
      const current = ++generation;
      const known = lastSettings.get(serverId);
      if (known) show(known);
      else setSettings(null);
      setLoadError(null);
      untrack(calls)
        .getProjectScaffold(serverId)
        .then(
          (next) => {
            if (current !== generation) return;
            lastSettings.set(serverId, next);
            show(next);
          },
          (error: unknown) => {
            if (current === generation) {
              lastSettings.delete(serverId);
              setSettings(null);
              setLoadError(errorMessage(error, t("server.settings.projectFilesLoadFailed")));
            }
          },
        );
    },
  );

  function save(change: Partial<ProjectScaffoldSetting>): void {
    const current = settings();
    if (!current) return;
    const wanted = { ...current, ...change, templateFolder: (change.templateFolder ?? current.templateFolder).trim() };
    if (
      wanted.templateCopy === current.templateCopy &&
      wanted.templateFolder === current.templateFolder &&
      wanted.fileMap === current.fileMap
    ) {
      setFolder(current.templateFolder);
      return;
    }
    const serverId = props.serverId;
    const request = ++generation;
    void props
      .run("projectScaffold", async () => {
        const next = await calls().setProjectScaffold(wanted, serverId);
        lastSettings.set(serverId, next);
        if (request === generation) show(next);
      })
      .then((saved) => {
        if (!saved && request === generation) setFolder(current.templateFolder);
      });
  }

  return (
    <Show
      when={settings()}
      fallback={
        <Item>
          <ItemContent>
            <ItemTitle>{t("server.settings.projectTemplate")}</ItemTitle>
            <ItemDescription>{loadError() ?? t("server.settings.projectTemplateDescription")}</ItemDescription>
          </ItemContent>
        </Item>
      }
    >
      {(current) => (
        <>
          <Item>
            <ItemContent>
              <ItemTitle id="server-settings-project-template-label">{t("server.settings.projectTemplate")}</ItemTitle>
              <ItemDescription>{t("server.settings.projectTemplateDescription")}</ItemDescription>
            </ItemContent>
            <ItemActions>
              <Switch
                checked={current().templateCopy}
                disabled={props.disabled}
                onChange={(templateCopy) => save({ templateCopy })}
                aria-labelledby="server-settings-project-template-label"
              />
            </ItemActions>
          </Item>
          <Show when={current().templateCopy}>
            <Item>
              <ItemContent>
                <ItemTitle id="server-settings-project-template-folder-label">
                  {t("server.settings.projectTemplateFolder")}
                </ItemTitle>
                <ItemDescription>{t("server.settings.projectTemplateFolderDescription")}</ItemDescription>
              </ItemContent>
              <ItemActions>
                <Input
                  size="md"
                  maxlength={PROJECT_TEMPLATE_FOLDER_MAX_LENGTH}
                  placeholder={t("server.settings.projectTemplateFolderPlaceholder")}
                  value={folder()}
                  disabled={props.disabled}
                  aria-labelledby="server-settings-project-template-folder-label"
                  onInput={(event) => setFolder(event.currentTarget.value)}
                  onBlur={() => save({ templateFolder: folder() })}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") event.currentTarget.blur();
                  }}
                />
              </ItemActions>
            </Item>
          </Show>
          <Item>
            <ItemContent>
              <ItemTitle id="server-settings-file-map-label">{t("server.settings.fileMap")}</ItemTitle>
              <ItemDescription>
                {t("server.settings.fileMapDescription", { path: PROJECT_FILE_MAP_PATH })}
              </ItemDescription>
            </ItemContent>
            <ItemActions>
              <Switch
                checked={current().fileMap}
                disabled={props.disabled}
                onChange={(fileMap) => save({ fileMap })}
                aria-labelledby="server-settings-file-map-label"
              />
            </ItemActions>
          </Item>
        </>
      )}
    </Show>
  );
}
