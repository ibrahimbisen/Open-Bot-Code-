import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Melde dich bei deinem Cloud-Sync-Server an, um deine Dateien in OpenBot Code zu nutzen.",
  "cloudSync.loadFailed": "OpenBot Code konnte den Cloud-Sync-Status nicht lesen.",
  "cloudSync.actionFailed": "Die Cloud-Sync-Aktion ist fehlgeschlagen.",
  "cloudSync.address.title": "Serveradresse",
  "cloudSync.address.description": "Die Adresse deines Cloud-Sync-Servers (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Konto",
  "cloudSync.account.description": "Dein Browser öffnet die Anmeldeseite des Servers.",
  "cloudSync.account.waiting": "Schließe die Anmeldung in deinem Browser ab.",
  "cloudSync.account.signedIn": "Angemeldet als {account}.",
  "cloudSync.account.expired": "Der Server hat die gespeicherte Anmeldung abgelehnt. Melde dich erneut an.",
  "cloudSync.signIn": "Anmelden",
  "cloudSync.signOut": "Abmelden",
  "cloudSync.cancel": "Abbrechen",
} as const satisfies PartialTranslation<typeof source>;
