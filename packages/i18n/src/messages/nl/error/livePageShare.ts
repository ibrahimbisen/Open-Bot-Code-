import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Log in bij Cloud Sync om livepagina's te delen.",
  "error.livePageShare.unauthorized":
    "De aanmelding bij Cloud Sync is niet meer geldig. Log opnieuw in om livepagina's te delen.",
  "error.livePageShare.unreachable":
    "OpenBot Code kan de Cloud Sync-server niet bereiken om te delen. Probeer het opnieuw.",
  "error.livePageShare.unexpectedAnswer": "De Cloud Sync-server stuurde een onverwacht antwoord over het delen.",
  "error.livePageShare.refused": "De Cloud Sync-server heeft dit deelverzoek geweigerd.",
  "error.livePageShare.notAllowed": "Je mag deze livepagina niet delen. Vraag het de eigenaar.",
  "error.livePageShare.editNotAllowed":
    "Je mag anderen deze livepagina niet laten bewerken, omdat je haar alleen kunt bekijken.",
  "error.livePageShare.pageMissing": "Deze livepagina staat niet meer op de Cloud Sync-server.",
  "error.livePageShare.personMissing": "De Cloud Sync-server kan niet delen met deze persoon of groep.",
  "error.livePageShare.alreadyShared": "Deze persoon of groep heeft al toegang tot de livepagina.",
  "error.livePageShare.shareMissing": "Deze toegang tot de livepagina bestaat niet meer.",
  "error.livePageShare.notChangeable": "Je mag deze toegang tot de livepagina niet wijzigen.",
} as const satisfies PartialTranslation<typeof source>;
