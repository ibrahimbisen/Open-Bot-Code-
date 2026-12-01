import { SIDEBAR_UNASSIGNED_SECTION_ID, type SidebarLayoutSnapshot } from "@codebot/contracts/ipc";
import type { AgentProfile } from "../../data";

/** The archived agents whose folder is this one. An agent in no folder, or in a deleted one, is in Unassigned. */
export function sidebarArchivedInSection(
  archived: readonly AgentProfile[] | undefined,
  layout: Pick<SidebarLayoutSnapshot, "sections" | "agentAssignments">,
  sectionId: string,
): AgentProfile[] {
  if (!archived || archived.length === 0) return [];
  const known = new Set(layout.sections.map((section) => section.id));
  return archived.filter((agent) => {
    const assigned = layout.agentAssignments[agent.id];
    const folder = assigned && known.has(assigned) ? assigned : SIDEBAR_UNASSIGNED_SECTION_ID;
    return folder === sectionId;
  });
}
