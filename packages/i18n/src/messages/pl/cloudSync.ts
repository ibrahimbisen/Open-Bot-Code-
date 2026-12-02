import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Zaloguj się na serwer Cloud Sync, aby używać swoich plików w OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code nie mógł odczytać stanu Cloud Sync.",
  "cloudSync.actionFailed": "Działanie Cloud Sync nie powiodło się.",
  "cloudSync.address.title": "Adres serwera",
  "cloudSync.address.description": "Adres twojego serwera Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Konto",
  "cloudSync.account.description": "Przeglądarka otworzy stronę logowania serwera.",
  "cloudSync.account.waiting": "Dokończ logowanie w przeglądarce.",
  "cloudSync.account.signedIn": "Zalogowano jako {account}.",
  "cloudSync.account.expired": "Serwer odrzucił zapisane logowanie. Zaloguj się ponownie.",
  "cloudSync.signIn": "Zaloguj się",
  "cloudSync.signOut": "Wyloguj się",
  "cloudSync.cancel": "Anuluj",
} as const satisfies PartialTranslation<typeof source>;
