import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Melde dich bei Cloud Sync an, um Live-Seiten zu teilen.",
  "error.livePageShare.unauthorized":
    "Die Cloud Sync-Anmeldung ist nicht mehr gültig. Melde dich erneut an, um Live-Seiten zu teilen.",
  "error.livePageShare.unreachable":
    "OpenBot Code kann den Cloud Sync-Server zum Teilen nicht erreichen. Versuche es erneut.",
  "error.livePageShare.unexpectedAnswer": "Der Cloud Sync-Server hat eine unerwartete Antwort zum Teilen gesendet.",
  "error.livePageShare.refused": "Der Cloud Sync-Server hat diese Anfrage zum Teilen abgelehnt.",
  "error.livePageShare.notAllowed": "Du darfst diese Live-Seite nicht teilen. Frage den Eigentümer.",
  "error.livePageShare.editNotAllowed":
    "Du darfst anderen keine Bearbeitung dieser Live-Seite erlauben, da du sie nur ansehen kannst.",
  "error.livePageShare.pageMissing": "Diese Live-Seite ist nicht mehr auf dem Cloud Sync-Server.",
  "error.livePageShare.personMissing": "Der Cloud Sync-Server kann nicht mit dieser Person oder Gruppe teilen.",
  "error.livePageShare.alreadyShared": "Diese Person oder Gruppe hat bereits Zugriff auf die Live-Seite.",
  "error.livePageShare.shareMissing": "Dieser Zugriff auf die Live-Seite existiert nicht mehr.",
  "error.livePageShare.notChangeable": "Du darfst diesen Zugriff auf die Live-Seite nicht ändern.",
} as const satisfies PartialTranslation<typeof source>;
