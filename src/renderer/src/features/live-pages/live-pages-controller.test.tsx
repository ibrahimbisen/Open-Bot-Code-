import type { CloudSyncStatus, LivePage, LivePagesList } from "@codebot/contracts/ipc";
import { render, screen } from "@solidjs/testing-library";
import { For } from "solid-js";
import { expect, it, vi } from "vitest";
import { createMockLivePages } from "../../preview/mock-live-pages";
import { createLivePagesController } from "./live-pages-controller";
import type { LivePagesPort } from "./live-pages-port";

function livePage(name: string): LivePage {
  return {
    path: `/${name}.live`,
    fileId: name,
    name,
    ownerId: "alex",
    ownerName: "Alex",
    mine: true,
    canEdit: true,
    modifiedAt: 0,
    version: name,
  };
}

function listOf(...names: string[]): LivePagesList {
  return { pages: names.map(livePage), complete: true };
}

function fakePort(status: () => CloudSyncStatus) {
  const answers: ((list: LivePagesList) => void)[] = [];
  const list = vi.fn(() => new Promise<LivePagesList>((resolve) => answers.push(resolve)));
  const port: LivePagesPort = {
    livePages: { ...createMockLivePages(), list },
    cloudSync: { status: async () => status(), onChanged: () => () => undefined },
  };
  const answer = (value: LivePagesList) => answers.shift()?.(value);
  return { port, list, answer };
}

function Pages(props: { port: LivePagesPort }) {
  const pages = createLivePagesController(props.port, () => undefined);
  return (
    <div>
      <p>{`phase ${pages.state.phase}`}</p>
      <For each={pages.list()?.pages ?? []}>{(page) => <p>{`page ${page.name}`}</p>}</For>
    </div>
  );
}

const signedIn = (account: string): CloudSyncStatus => ({
  state: "signed-in",
  serverUrl: "https://cloud.example.com",
  account,
  error: null,
});

it("shows the last list again at once and then reads it from the server", async () => {
  let account = "alex";
  const { port, list, answer } = fakePort(() => signedIn(account));

  const first = render(() => <Pages port={port} />);
  await screen.findByText("phase loading");
  await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(1));
  answer(listOf("Board"));
  await screen.findByText("page Board");
  first.unmount();

  const second = render(() => <Pages port={port} />);
  await screen.findByText("page Board");
  expect(screen.queryByText("phase loading")).toBeNull();
  await vi.waitFor(() => expect(list).toHaveBeenCalledTimes(2));
  answer(listOf("Board", "Notes"));
  await screen.findByText("page Notes");
  second.unmount();

  account = "maya";
  render(() => <Pages port={port} />);
  await screen.findByText("phase loading");
  expect(screen.queryByText("page Board")).toBeNull();
});

it("does not show the list of another port", async () => {
  const one = fakePort(() => signedIn("alex"));
  const first = render(() => <Pages port={one.port} />);
  await vi.waitFor(() => expect(one.list).toHaveBeenCalledTimes(1));
  one.answer(listOf("Board"));
  await screen.findByText("page Board");
  first.unmount();

  const other = fakePort(() => signedIn("alex"));
  render(() => <Pages port={other.port} />);
  await screen.findByText("phase loading");
  expect(screen.queryByText("page Board")).toBeNull();
});
