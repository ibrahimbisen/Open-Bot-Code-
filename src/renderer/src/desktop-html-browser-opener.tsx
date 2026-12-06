import { toast } from "@codebot/ui";
import { HtmlBrowserOpener } from "@codebot/ui/features/conversation/html-browser-opener";
import { useText } from "@codebot/ui/text";
import type { JSX } from "@solidjs/web";
import { appPort } from "./app-port";

export function DesktopHtmlBrowserOpener(props: { children: JSX.Element }): JSX.Element {
  const { t } = useText();
  const open = (html: string) => {
    appPort()
      .openHtmlInBrowser(html)
      .catch((error: unknown) => toast.error(t("chat.preview.openInBrowserFailed"), { error }));
  };
  return <HtmlBrowserOpener open={open}>{props.children}</HtmlBrowserOpener>;
}
