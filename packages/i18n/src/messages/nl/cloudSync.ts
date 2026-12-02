import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Log in op je Cloud Sync-server om je bestanden in OpenBot Code te gebruiken.",
  "cloudSync.loadFailed": "OpenBot Code kon de Cloud Sync-status niet lezen.",
  "cloudSync.actionFailed": "De Cloud Sync-actie is mislukt.",
  "cloudSync.address.title": "Serveradres",
  "cloudSync.address.description": "Het adres van je Cloud Sync-server (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Account",
  "cloudSync.account.description": "Je browser opent de inlogpagina van de server.",
  "cloudSync.account.waiting": "Rond het inloggen af in je browser.",
  "cloudSync.account.signedIn": "Ingelogd als {account}.",
  "cloudSync.account.expired": "De server heeft de opgeslagen login geweigerd. Log opnieuw in.",
  "cloudSync.signIn": "Inloggen",
  "cloudSync.signOut": "Uitloggen",
  "cloudSync.cancel": "Annuleren",
} as const satisfies PartialTranslation<typeof source>;
