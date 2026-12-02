import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Teilen",
  "livePages.share.title": "{name} teilen",
  "livePages.share.description": "Personen und Gruppen auf deinem Cloud Sync-Server können diese Live-Seite öffnen.",
  "livePages.share.ownerNote":
    "Diese Live-Seite gehört {owner}. Du kannst sie nur teilen, wenn der Eigentümer es erlaubt.",
  "livePages.share.search": "Personen oder Gruppen suchen",
  "livePages.share.searchHint": "Gib mindestens zwei Zeichen ein.",
  "livePages.share.searching": "Suche läuft…",
  "livePages.share.results": "Suchergebnisse",
  "livePages.share.add": "{name} hinzufügen",
  "livePages.share.newAccess": "Zugriff für neue Personen",
  "livePages.share.access": "Wer hat Zugriff",
  "livePages.share.empty": "Noch mit niemandem geteilt.",
  "livePages.share.permission": "Zugriff für {name}",
  "livePages.share.canView": "Ansehen",
  "livePages.share.canEdit": "Bearbeiten",
  "livePages.share.group": "Gruppe",
  "livePages.share.link": "Öffentlicher Link",
  "livePages.share.email": "E-Mail-Link",
  "livePages.share.other": "Andere Freigabe",
  "livePages.share.readOnly": "Du kannst das nur in Cloud Sync ändern.",
  "livePages.share.remove": "{name} entfernen",
  "livePages.share.removeTitle": "Zugriff für {name} entfernen?",
  "livePages.share.removeDescription": "{name} kann diese Live-Seite über diese Freigabe nicht mehr öffnen.",
  "livePages.share.loadFailed": "OpenBot Code konnte nicht lesen, wer Zugriff hat.",
  "livePages.share.searchFailed": "Die Suche ist fehlgeschlagen.",
  "livePages.share.actionFailed": "Die Änderung der Freigabe ist fehlgeschlagen.",
} as const satisfies PartialTranslation<typeof source>;
