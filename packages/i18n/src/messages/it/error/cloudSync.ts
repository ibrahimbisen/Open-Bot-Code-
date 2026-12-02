import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Inserisci un indirizzo https valido del server Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code non riesce a raggiungere il server Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "Il server Cloud Sync ha inviato una risposta inattesa.",
  "error.cloudSync.signInExpired": "L’accesso a Cloud Sync è scaduto. Accedi di nuovo.",
  "error.cloudSync.signInRefused": "Il server Cloud Sync ha rifiutato l’accesso.",
  "error.cloudSync.fileUnreadable": "Il file di accesso a Cloud Sync non è leggibile. Accedi di nuovo.",
  "error.cloudSync.revokeFailed":
    "Sei uscito qui, ma il server non ha rimosso la password dell’app. Rimuovila nelle impostazioni di sicurezza del server.",
} as const satisfies PartialTranslation<typeof source>;
