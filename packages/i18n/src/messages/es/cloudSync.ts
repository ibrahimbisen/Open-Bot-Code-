import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Inicia sesión en tu servidor Cloud Sync para usar tus archivos en OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code no pudo leer el estado de Cloud Sync.",
  "cloudSync.actionFailed": "La acción de Cloud Sync falló.",
  "cloudSync.address.title": "Dirección del servidor",
  "cloudSync.address.description": "La dirección de tu servidor Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Cuenta",
  "cloudSync.account.description": "Tu navegador abre la página de inicio de sesión del servidor.",
  "cloudSync.account.waiting": "Termina el inicio de sesión en tu navegador.",
  "cloudSync.account.signedIn": "Sesión iniciada como {account}.",
  "cloudSync.account.expired": "El servidor rechazó el inicio de sesión guardado. Vuelve a iniciar sesión.",
  "cloudSync.signIn": "Iniciar sesión",
  "cloudSync.signOut": "Cerrar sesión",
  "cloudSync.cancel": "Cancelar",
} as const satisfies PartialTranslation<typeof source>;
