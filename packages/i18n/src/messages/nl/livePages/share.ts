import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Delen",
  "livePages.share.title": "{name} delen",
  "livePages.share.description": "Personen en groepen op je Cloud Sync-server kunnen deze livepagina openen.",
  "livePages.share.ownerNote":
    "Deze livepagina is van {owner}. Je kunt haar alleen delen als de eigenaar dat toestaat.",
  "livePages.share.search": "Personen of groepen zoeken",
  "livePages.share.searchHint": "Typ minstens twee tekens.",
  "livePages.share.searching": "Zoeken…",
  "livePages.share.results": "Zoekresultaten",
  "livePages.share.add": "{name} toevoegen",
  "livePages.share.newAccess": "Toegang voor nieuwe personen",
  "livePages.share.access": "Wie heeft toegang",
  "livePages.share.empty": "Nog met niemand gedeeld.",
  "livePages.share.permission": "Toegang voor {name}",
  "livePages.share.canView": "Bekijken",
  "livePages.share.canEdit": "Bewerken",
  "livePages.share.group": "Groep",
  "livePages.share.link": "Openbare link",
  "livePages.share.email": "E-maillink",
  "livePages.share.other": "Andere share",
  "livePages.share.readOnly": "Je kunt dit alleen in Cloud Sync wijzigen.",
  "livePages.share.remove": "{name} verwijderen",
  "livePages.share.removeTitle": "Toegang voor {name} verwijderen?",
  "livePages.share.removeDescription": "{name} kan deze livepagina niet meer openen via deze share.",
  "livePages.share.loadFailed": "OpenBot Code kon niet lezen wie toegang heeft.",
  "livePages.share.searchFailed": "Het zoeken is mislukt.",
  "livePages.share.actionFailed": "Het wijzigen van het delen is mislukt.",
} as const satisfies PartialTranslation<typeof source>;
