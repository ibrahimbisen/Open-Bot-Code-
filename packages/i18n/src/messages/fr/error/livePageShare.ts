import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Connectez-vous à Cloud Sync pour partager des pages en direct.",
  "error.livePageShare.unauthorized":
    "La connexion à Cloud Sync n’est plus valide. Reconnectez-vous pour partager des pages en direct.",
  "error.livePageShare.unreachable":
    "OpenBot Code ne peut pas joindre le serveur Cloud Sync pour le partage. Réessayez.",
  "error.livePageShare.unexpectedAnswer": "Le serveur Cloud Sync a envoyé une réponse inattendue sur le partage.",
  "error.livePageShare.refused": "Le serveur Cloud Sync a refusé cette demande de partage.",
  "error.livePageShare.notAllowed": "Vous ne pouvez pas partager cette page en direct. Demandez à son propriétaire.",
  "error.livePageShare.editNotAllowed":
    "Vous ne pouvez pas autoriser d’autres personnes à modifier cette page en direct, car vous pouvez seulement la consulter.",
  "error.livePageShare.pageMissing": "Cette page en direct n’est plus sur le serveur Cloud Sync.",
  "error.livePageShare.personMissing": "Le serveur Cloud Sync ne peut pas partager avec cette personne ou ce groupe.",
  "error.livePageShare.alreadyShared": "Cette personne ou ce groupe a déjà accès à la page en direct.",
  "error.livePageShare.shareMissing": "Cet accès à la page en direct n’existe plus.",
  "error.livePageShare.notChangeable": "Vous ne pouvez pas modifier cet accès à la page en direct.",
} as const satisfies PartialTranslation<typeof source>;
