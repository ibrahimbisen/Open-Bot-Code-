import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Accedi a Cloud Sync per condividere le pagine live.",
  "error.livePageShare.unauthorized":
    "L'accesso a Cloud Sync non è più valido. Accedi di nuovo per condividere le pagine live.",
  "error.livePageShare.unreachable":
    "OpenBot Code non riesce a raggiungere il server Cloud Sync per la condivisione. Riprova.",
  "error.livePageShare.unexpectedAnswer": "Il server Cloud Sync ha inviato una risposta imprevista sulla condivisione.",
  "error.livePageShare.refused": "Il server Cloud Sync ha rifiutato questa richiesta di condivisione.",
  "error.livePageShare.notAllowed": "Non puoi condividere questa pagina live. Chiedi al proprietario.",
  "error.livePageShare.editNotAllowed":
    "Non puoi consentire ad altri di modificare questa pagina live, perché puoi solo visualizzarla.",
  "error.livePageShare.pageMissing": "Questa pagina live non è più sul server Cloud Sync.",
  "error.livePageShare.personMissing": "Il server Cloud Sync non può condividere con questa persona o questo gruppo.",
  "error.livePageShare.alreadyShared": "Questa persona o questo gruppo ha già accesso alla pagina live.",
  "error.livePageShare.shareMissing": "Questo accesso alla pagina live non esiste più.",
  "error.livePageShare.notChangeable": "Non puoi modificare questo accesso alla pagina live.",
} as const satisfies PartialTranslation<typeof source>;
