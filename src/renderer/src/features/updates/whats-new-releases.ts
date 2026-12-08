import type { WhatsNewRelease } from "@codebot/ui/features/updates/whats-new";
import { z } from "zod";
import { releaseVersion } from "./whats-new-history";
import notesUrl from "./whats-new-releases.json?url&no-inline";

const releaseSchema = z.object({
  version: z.string().refine((value) => releaseVersion(value) !== null),
  date: z.string().regex(/^\d{4}-\d{2}-\d{2}$/),
  notices: z.array(z.string()),
  groups: z.array(z.object({ type: z.enum(["added", "changed", "fixed"]), items: z.array(z.string()) })),
});

const whatsNewReleasesSchema = z.array(releaseSchema);

export async function loadWhatsNewReleases(signal: AbortSignal): Promise<WhatsNewRelease[]> {
  const response = await fetch(notesUrl, { signal });
  if (!response.ok) throw new Error("Release notes are unavailable.");
  return whatsNewReleasesSchema.parse(await response.json());
}
