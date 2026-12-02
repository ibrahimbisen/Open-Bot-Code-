import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Inicia sesión en Cloud Sync para compartir páginas en vivo.",
  "error.livePageShare.unauthorized":
    "La sesión de Cloud Sync ya no es válida. Inicia sesión de nuevo para compartir páginas en vivo.",
  "error.livePageShare.unreachable":
    "OpenBot Code no puede conectar con el servidor de Cloud Sync para compartir. Inténtalo de nuevo.",
  "error.livePageShare.unexpectedAnswer":
    "El servidor de Cloud Sync envió una respuesta inesperada sobre el uso compartido.",
  "error.livePageShare.refused": "El servidor de Cloud Sync rechazó esta solicitud de uso compartido.",
  "error.livePageShare.notAllowed": "No puedes compartir esta página en vivo. Pregunta a su propietario.",
  "error.livePageShare.editNotAllowed":
    "No puedes permitir que otros editen esta página en vivo porque solo puedes verla.",
  "error.livePageShare.pageMissing": "Esta página en vivo ya no está en el servidor de Cloud Sync.",
  "error.livePageShare.personMissing": "El servidor de Cloud Sync no puede compartir con esta persona o grupo.",
  "error.livePageShare.alreadyShared": "Esta persona o grupo ya tiene acceso a la página en vivo.",
  "error.livePageShare.shareMissing": "Este acceso a la página en vivo ya no existe.",
  "error.livePageShare.notChangeable": "No puedes cambiar este acceso a la página en vivo.",
} as const satisfies PartialTranslation<typeof source>;
