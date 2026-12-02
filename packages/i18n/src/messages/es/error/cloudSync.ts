import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Escribe una dirección https válida del servidor Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code no puede conectar con el servidor Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "El servidor Cloud Sync envió una respuesta inesperada.",
  "error.cloudSync.signInExpired": "El inicio de sesión de Cloud Sync caducó. Vuelve a iniciar sesión.",
  "error.cloudSync.signInRefused": "El servidor Cloud Sync rechazó el inicio de sesión.",
  "error.cloudSync.fileUnreadable":
    "No se puede leer el archivo de inicio de sesión de Cloud Sync. Vuelve a iniciar sesión.",
  "error.cloudSync.revokeFailed":
    "Cerraste la sesión aquí, pero el servidor no eliminó la contraseña de aplicación. Elimínala en los ajustes de seguridad del servidor.",
} as const satisfies PartialTranslation<typeof source>;
