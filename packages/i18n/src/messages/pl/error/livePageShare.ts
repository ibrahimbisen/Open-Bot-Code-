import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Zaloguj się do Cloud Sync, aby udostępniać strony na żywo.",
  "error.livePageShare.unauthorized":
    "Logowanie do Cloud Sync nie jest już ważne. Zaloguj się ponownie, aby udostępniać strony na żywo.",
  "error.livePageShare.unreachable":
    "OpenBot Code nie może połączyć się z serwerem Cloud Sync w celu udostępniania. Spróbuj ponownie.",
  "error.livePageShare.unexpectedAnswer": "Serwer Cloud Sync wysłał nieoczekiwaną odpowiedź dotyczącą udostępniania.",
  "error.livePageShare.refused": "Serwer Cloud Sync odrzucił to żądanie udostępniania.",
  "error.livePageShare.notAllowed": "Nie możesz udostępnić tej strony na żywo. Zapytaj właściciela.",
  "error.livePageShare.editNotAllowed":
    "Nie możesz pozwolić innym na edycję tej strony na żywo, ponieważ możesz ją tylko wyświetlać.",
  "error.livePageShare.pageMissing": "Tej strony na żywo nie ma już na serwerze Cloud Sync.",
  "error.livePageShare.personMissing": "Serwer Cloud Sync nie może udostępnić strony tej osobie lub grupie.",
  "error.livePageShare.alreadyShared": "Ta osoba lub grupa ma już dostęp do strony na żywo.",
  "error.livePageShare.shareMissing": "Ten dostęp do strony na żywo już nie istnieje.",
  "error.livePageShare.notChangeable": "Nie możesz zmienić tego dostępu do strony na żywo.",
} as const satisfies PartialTranslation<typeof source>;
