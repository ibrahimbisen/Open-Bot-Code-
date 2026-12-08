import { installPointerFocusGuard } from "@codebot/ui/pointer-focus";
import type { Preview } from "storybook-solidjs-vite";
import { StaticI18nProvider } from "../src/renderer/src/i18n-context";
import "../src/renderer/src/styles.css";
import "./preview.css";

installPointerFocusGuard();

const preview: Preview = {
  globalTypes: {
    colorScheme: {
      description: "Color scheme",
      toolbar: { icon: "contrast", items: ["dark", "light"], dynamicTitle: true },
    },
  },
  initialGlobals: { colorScheme: "dark" },
  decorators: [
    (Story, context) => {
      document.documentElement.dataset.codebotColorScheme = context.globals.colorScheme === "light" ? "light" : "dark";
      return (
        <StaticI18nProvider locale="en">
          <Story />
        </StaticI18nProvider>
      );
    },
  ],
  parameters: {
    layout: "fullscreen",
    a11y: {
      test: "error",
    },
    controls: {
      expanded: true,
    },
  },
};

export default preview;
