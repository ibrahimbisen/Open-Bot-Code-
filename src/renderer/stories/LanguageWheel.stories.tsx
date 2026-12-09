import type { TranslatedLocale } from "@codebot/i18n";
import { resolveLocale } from "@codebot/i18n";
import { LanguageWheel } from "@codebot/ui/features/account/LanguageWheel";
import { TextProvider } from "@codebot/ui/text";
import { createSignal, untrack } from "solid-js";
import { fn } from "storybook/test";
import type { Meta, StoryObj } from "storybook-solidjs-vite";

interface WheelArgs {
  systemLocale: string;
  onContinue: () => void;
}

function LiveWheel(props: WheelArgs) {
  const [language, setLanguage] = createSignal<TranslatedLocale>(
    untrack(() => resolveLocale("system", props.systemLocale)),
  );
  return (
    <TextProvider locale={language()}>
      <LanguageWheel
        variant="production"
        systemLocale={props.systemLocale}
        language={language()}
        onChange={setLanguage}
        onContinue={props.onContinue}
      />
    </TextProvider>
  );
}

const meta = {
  title: "Auth/LanguageWheel",
  component: LiveWheel,
  args: { systemLocale: "en-US", onContinue: fn() },
  argTypes: {
    systemLocale: {
      control: "select",
      options: ["en-US", "en-GB", "ru-RU", "tr-TR"],
    },
  },
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof LiveWheel>;

export default meta;
type Story = StoryObj<typeof meta>;

export const English: Story = {};

export const TurkishComputer: Story = { args: { systemLocale: "tr-TR" } };

export const RussianComputer: Story = { args: { systemLocale: "ru-RU" } };
