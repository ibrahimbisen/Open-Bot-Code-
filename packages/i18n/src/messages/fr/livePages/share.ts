import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Partager",
  "livePages.share.title": "Partager {name}",
  "livePages.share.description":
    "Les personnes et les groupes de votre serveur Cloud Sync peuvent ouvrir cette page en direct.",
  "livePages.share.ownerNote":
    "Cette page en direct appartient à {owner}. Vous ne pouvez la partager que si son propriétaire l’autorise.",
  "livePages.share.search": "Rechercher des personnes ou des groupes",
  "livePages.share.searchHint": "Saisissez au moins deux caractères.",
  "livePages.share.searching": "Recherche…",
  "livePages.share.results": "Résultats de la recherche",
  "livePages.share.add": "Ajouter {name}",
  "livePages.share.newAccess": "Accès des nouvelles personnes",
  "livePages.share.access": "Qui a accès",
  "livePages.share.empty": "Pas encore partagée.",
  "livePages.share.permission": "Accès de {name}",
  "livePages.share.canView": "Lecture",
  "livePages.share.canEdit": "Modification",
  "livePages.share.group": "Groupe",
  "livePages.share.link": "Lien public",
  "livePages.share.email": "Lien par e-mail",
  "livePages.share.other": "Autre partage",
  "livePages.share.readOnly": "Vous ne pouvez modifier cela que dans Cloud Sync.",
  "livePages.share.remove": "Retirer {name}",
  "livePages.share.removeTitle": "Retirer l’accès de {name} ?",
  "livePages.share.removeDescription": "{name} ne pourra plus ouvrir cette page en direct grâce à ce partage.",
  "livePages.share.loadFailed": "OpenBot Code n’a pas pu lire qui a accès.",
  "livePages.share.searchFailed": "La recherche a échoué.",
  "livePages.share.actionFailed": "La modification du partage a échoué.",
} as const satisfies PartialTranslation<typeof source>;
