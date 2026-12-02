import type { CloudSyncState } from "@codebot/contracts/ipc";
import { createSignal, createStore } from "solid-js";
import type { Meta, StoryObj } from "storybook-solidjs-vite";
import { LivePagesList } from "../src/features/live-pages/LivePagesList";
import { createLivePagesController } from "../src/features/live-pages/live-pages-controller";
import type { LivePageQuery } from "../src/features/live-pages/live-pages-view";
import { PlatformProvider } from "../src/platform";
import { createMockLivePages, type MockLivePagesOptions } from "../src/preview/mock-live-pages";

const ignore = () => undefined;

function LivePagesStory(props: { seed?: MockLivePagesOptions; account?: CloudSyncState }) {
  const [query, setQuery] = createStore<LivePageQuery>({ search: "", filter: "all", sort: "newest" });
  const [activePath, setActivePath] = createSignal<string | null>(null);
  const state = props.account ?? "signed-in";
  const pages = createLivePagesController(
    {
      livePages: createMockLivePages(props.seed),
      cloudSync: {
        status: async () => ({ state, serverUrl: "https://cloud.example.com", account: "alex", error: null }),
        onChanged: () => ignore,
      },
    },
    ignore,
  );
  return (
    <PlatformProvider>
      <div style={{ height: "100vh" }}>
        <LivePagesList
          pages={pages}
          query={query}
          onQueryChange={(change) =>
            setQuery((draft) => {
              Object.assign(draft, change);
            })
          }
          activePath={activePath()}
          onActivePathChange={setActivePath}
          onOpen={ignore}
          onSignIn={ignore}
          onClose={ignore}
        />
      </div>
    </PlatformProvider>
  );
}

const meta = {
  title: "Live Pages/List",
  parameters: { layout: "fullscreen" },
} satisfies Meta;

export default meta;
type Story = StoryObj<typeof meta>;

export const Default: Story = { render: () => <LivePagesStory /> };
export const ManyPages: Story = { render: () => <LivePagesStory seed={{ count: 2000 }} /> };
export const Incomplete: Story = { render: () => <LivePagesStory seed={{ complete: false }} /> };
export const Empty: Story = { render: () => <LivePagesStory seed={{ count: 0 }} /> };
export const SignedOut: Story = { render: () => <LivePagesStory account="signed-out" /> };
export const Expired: Story = { render: () => <LivePagesStory account="expired" /> };
