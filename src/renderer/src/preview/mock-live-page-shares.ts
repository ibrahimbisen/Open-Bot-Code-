import type { CodeBotDesktopApi, LivePagePerson, LivePageShare } from "@codebot/contracts/ipc";

const PEOPLE: readonly LivePagePerson[] = [
  { target: "user", id: "sam", label: "Sam Rivera" },
  { target: "user", id: "jo", label: "Jo Lindqvist" },
  { target: "group", id: "design", label: "Design" },
];

export function createMockLivePageShares(): CodeBotDesktopApi["livePageShares"] {
  let nextId = 2;
  const sharesByPath = new Map<string, LivePageShare[]>();
  const read = (path: string): LivePageShare[] =>
    sharesByPath.get(path) ?? [{ id: "1", kind: "link", withId: "", label: "", canEdit: false, canChange: false }];
  const save = (path: string, shares: LivePageShare[]): LivePageShare[] => {
    sharesByPath.set(path, shares);
    return structuredClone(shares);
  };
  return {
    list: async ({ path }) => structuredClone(read(path)),
    people: async ({ path, query }) =>
      PEOPLE.filter(
        (person) =>
          person.label.toLowerCase().includes(query.toLowerCase()) &&
          !read(path).some((share) => share.kind === person.target && share.withId === person.id),
      ),
    add: async ({ path, target, id, canEdit }) => {
      const label = PEOPLE.find((person) => person.target === target && person.id === id)?.label ?? id;
      const share: LivePageShare = { id: String(nextId++), kind: target, withId: id, label, canEdit, canChange: true };
      return save(path, [...read(path), share]);
    },
    change: async ({ path, shareId, canEdit }) =>
      save(
        path,
        read(path).map((share) => (share.id === shareId ? { ...share, canEdit } : share)),
      ),
    remove: async ({ path, shareId }) =>
      save(
        path,
        read(path).filter((share) => share.id !== shareId),
      ),
  };
}
