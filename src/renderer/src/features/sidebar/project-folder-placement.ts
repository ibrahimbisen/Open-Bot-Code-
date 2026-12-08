import {
  SIDEBAR_PEOPLE_SECTION_ID,
  type SidebarLayoutSnapshot,
  type SidebarSection,
  sidebarFolderParents,
} from "@codebot/contracts/ipc";
import { z } from "zod";

export const projectFolderPlacementsSchema = z.record(
  z.string(),
  z.object({ parentId: z.string().nullable(), beforeSectionId: z.string().nullable() }),
);
export type ProjectFolderPlacements = z.infer<typeof projectFolderPlacementsSchema>;
export type ProjectFolderPlacement = ProjectFolderPlacements[string];

export interface ProjectFolder {
  projectId: string;
  sectionId: string;
  name: string;
}

type FolderLayout = Pick<SidebarLayoutSnapshot, "sections" | "order">;

interface WaitingFolder {
  sectionId: string;
  beforeSectionId: string | null;
}

function insertBefore(order: string[], folder: WaitingFolder): void {
  const index = folder.beforeSectionId === null ? -1 : order.indexOf(folder.beforeSectionId);
  order.splice(index >= 0 ? index : order.length, 0, folder.sectionId);
}

export function mergeProjectFolders(
  base: SidebarLayoutSnapshot,
  folders: readonly ProjectFolder[],
  placements: ProjectFolderPlacements,
): FolderLayout {
  const serverSectionIds = new Set(base.sections.map((section) => section.id));
  const order = [...base.order];
  const sections: SidebarSection[] = [];
  const unplaced: string[] = [];
  let waiting: WaitingFolder[] = [];
  for (const folder of folders) {
    const placement = placements[folder.projectId];
    const parentId = placement?.parentId && serverSectionIds.has(placement.parentId) ? placement.parentId : null;
    sections.push(
      parentId ? { id: folder.sectionId, name: folder.name, parentId } : { id: folder.sectionId, name: folder.name },
    );
    if (placement) waiting.push({ sectionId: folder.sectionId, beforeSectionId: placement.beforeSectionId });
    else unplaced.push(folder.sectionId);
  }
  order.splice(base.order[0] === SIDEBAR_PEOPLE_SECTION_ID ? 1 : 0, 0, ...unplaced);
  while (waiting.length > 0) {
    const ready = waiting.filter((folder) => folder.beforeSectionId === null || order.includes(folder.beforeSectionId));
    const batch = ready.length > 0 ? ready : waiting.slice(0, 1);
    for (const folder of batch) insertBefore(order, folder);
    waiting = waiting.filter((folder) => !batch.includes(folder));
  }
  return { sections: [...sections, ...base.sections], order };
}

export interface FolderDrop {
  sectionId: string;
  parentId: string | null;
  beforeSectionId: string | null;
}

export interface FolderDropResult {
  serverBeforeSectionId: string | null;
  placements: Map<string, ProjectFolderPlacement>;
}

export function dropFolder(
  merged: FolderLayout,
  projectSectionIds: ReadonlySet<string>,
  drop: FolderDrop,
): FolderDropResult {
  const parents = sidebarFolderParents(merged);
  const parentOf = (sectionId: string) => parents.get(sectionId) ?? null;
  const siblingsIn = (parentId: string | null) =>
    merged.order.filter((sectionId) => sectionId !== drop.sectionId && parentOf(sectionId) === parentId);
  const target = siblingsIn(drop.parentId);
  const index = drop.beforeSectionId === null ? -1 : target.indexOf(drop.beforeSectionId);
  const position = index >= 0 ? index : target.length;
  target.splice(position, 0, drop.sectionId);
  const placements = new Map<string, ProjectFolderPlacement>();
  const anchor = (parentId: string | null, siblings: readonly string[]) => {
    siblings.forEach((sectionId, at) => {
      if (projectSectionIds.has(sectionId))
        placements.set(sectionId, { parentId, beforeSectionId: siblings[at + 1] ?? null });
    });
  };
  anchor(drop.parentId, target);
  const formerParentId = merged.order.includes(drop.sectionId) ? parentOf(drop.sectionId) : drop.parentId;
  if (formerParentId !== drop.parentId) anchor(formerParentId, siblingsIn(formerParentId));
  const serverBeforeSectionId =
    target.slice(position + 1).find((sectionId) => !projectSectionIds.has(sectionId)) ?? null;
  return { serverBeforeSectionId, placements };
}
