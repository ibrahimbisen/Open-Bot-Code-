import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Wpisz prawidłowy adres https serwera Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code nie może połączyć się z serwerem Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "Serwer Cloud Sync wysłał nieoczekiwaną odpowiedź.",
  "error.cloudSync.signInExpired": "Logowanie do Cloud Sync wygasło. Zaloguj się ponownie.",
  "error.cloudSync.signInRefused": "Serwer Cloud Sync odrzucił logowanie.",
  "error.cloudSync.fileUnreadable": "Nie można odczytać pliku logowania Cloud Sync. Zaloguj się ponownie.",
  "error.cloudSync.revokeFailed":
    "Wylogowano tutaj, ale serwer nie usunął hasła aplikacji. Usuń je w ustawieniach zabezpieczeń serwera.",
} as const satisfies PartialTranslation<typeof source>;
