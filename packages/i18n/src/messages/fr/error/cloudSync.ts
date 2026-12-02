import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Saisissez une adresse https valide du serveur Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code ne peut pas joindre le serveur Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "Le serveur Cloud Sync a envoyé une réponse inattendue.",
  "error.cloudSync.signInExpired": "La connexion à Cloud Sync a expiré. Reconnectez-vous.",
  "error.cloudSync.signInRefused": "Le serveur Cloud Sync a refusé la connexion.",
  "error.cloudSync.fileUnreadable": "Le fichier de connexion à Cloud Sync est illisible. Reconnectez-vous.",
  "error.cloudSync.revokeFailed":
    "Vous êtes déconnecté ici, mais le serveur n’a pas supprimé le mot de passe d’application. Supprimez-le dans les réglages de sécurité du serveur.",
} as const satisfies PartialTranslation<typeof source>;
