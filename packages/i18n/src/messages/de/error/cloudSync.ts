import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Gib eine gültige https-Adresse des Cloud-Sync-Servers ein.",
  "error.cloudSync.unreachable": "OpenBot Code kann den Cloud-Sync-Server nicht erreichen.",
  "error.cloudSync.unexpectedAnswer": "Der Cloud-Sync-Server hat eine unerwartete Antwort gesendet.",
  "error.cloudSync.signInExpired": "Die Cloud-Sync-Anmeldung ist abgelaufen. Melde dich erneut an.",
  "error.cloudSync.signInRefused": "Der Cloud-Sync-Server hat die Anmeldung abgelehnt.",
  "error.cloudSync.fileUnreadable": "Die Cloud-Sync-Anmeldedatei ist nicht lesbar. Melde dich erneut an.",
  "error.cloudSync.revokeFailed":
    "Du bist hier abgemeldet, aber der Server hat das App-Passwort nicht entfernt. Entferne es in den Sicherheitseinstellungen des Servers.",
} as const satisfies PartialTranslation<typeof source>;
