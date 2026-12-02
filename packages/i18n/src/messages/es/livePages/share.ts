import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Compartir",
  "livePages.share.title": "Compartir {name}",
  "livePages.share.description":
    "Las personas y los grupos de tu servidor de Cloud Sync pueden abrir esta página en vivo.",
  "livePages.share.ownerNote":
    "Esta página en vivo es de {owner}. Solo puedes compartirla si su propietario lo permite.",
  "livePages.share.search": "Buscar personas o grupos",
  "livePages.share.searchHint": "Escribe al menos dos caracteres.",
  "livePages.share.searching": "Buscando…",
  "livePages.share.results": "Resultados de la búsqueda",
  "livePages.share.add": "Añadir a {name}",
  "livePages.share.newAccess": "Acceso para nuevas personas",
  "livePages.share.access": "Quién tiene acceso",
  "livePages.share.empty": "Aún no se comparte con nadie.",
  "livePages.share.permission": "Acceso de {name}",
  "livePages.share.canView": "Puede ver",
  "livePages.share.canEdit": "Puede editar",
  "livePages.share.group": "Grupo",
  "livePages.share.link": "Enlace público",
  "livePages.share.email": "Enlace por correo",
  "livePages.share.other": "Otro acceso",
  "livePages.share.readOnly": "Solo puedes cambiar esto en Cloud Sync.",
  "livePages.share.remove": "Quitar a {name}",
  "livePages.share.removeTitle": "¿Quitar el acceso de {name}?",
  "livePages.share.removeDescription": "{name} ya no podrá abrir esta página en vivo con este acceso.",
  "livePages.share.loadFailed": "OpenBot Code no pudo leer quién tiene acceso.",
  "livePages.share.searchFailed": "La búsqueda falló.",
  "livePages.share.actionFailed": "No se pudo cambiar el uso compartido.",
} as const satisfies PartialTranslation<typeof source>;
