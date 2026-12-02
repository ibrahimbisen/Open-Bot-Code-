import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Accedi al tuo server Cloud Sync per usare i tuoi file in OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code non è riuscito a leggere lo stato di Cloud Sync.",
  "cloudSync.actionFailed": "L’azione di Cloud Sync non è riuscita.",
  "cloudSync.address.title": "Indirizzo del server",
  "cloudSync.address.description": "L’indirizzo del tuo server Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Account",
  "cloudSync.account.description": "Il browser apre la pagina di accesso del server.",
  "cloudSync.account.waiting": "Completa l’accesso nel browser.",
  "cloudSync.account.signedIn": "Accesso eseguito come {account}.",
  "cloudSync.account.expired": "Il server ha rifiutato l’accesso salvato. Accedi di nuovo.",
  "cloudSync.signIn": "Accedi",
  "cloudSync.signOut": "Esci",
  "cloudSync.cancel": "Annulla",
} as const satisfies PartialTranslation<typeof source>;
