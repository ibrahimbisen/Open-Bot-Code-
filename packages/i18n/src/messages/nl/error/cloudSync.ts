import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Voer een geldig https-adres van de Cloud Sync-server in.",
  "error.cloudSync.unreachable": "OpenBot Code kan de Cloud Sync-server niet bereiken.",
  "error.cloudSync.unexpectedAnswer": "De Cloud Sync-server stuurde een onverwacht antwoord.",
  "error.cloudSync.signInExpired": "De Cloud Sync-login is verlopen. Log opnieuw in.",
  "error.cloudSync.signInRefused": "De Cloud Sync-server heeft de login geweigerd.",
  "error.cloudSync.fileUnreadable": "Het Cloud Sync-loginbestand is onleesbaar. Log opnieuw in.",
  "error.cloudSync.revokeFailed":
    "Je bent hier uitgelogd, maar de server heeft het app-wachtwoord niet verwijderd. Verwijder het in de beveiligingsinstellingen van de server.",
} as const satisfies PartialTranslation<typeof source>;
