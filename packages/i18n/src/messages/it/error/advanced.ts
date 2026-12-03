import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/advanced";

export const messages = {
  "error.advanced.unsupported":
    "Questo server non supporta gli interruttori delle funzioni avanzate. Aggiorna il server.",
  "error.advanced.invalidChange": "La modifica della funzione avanzata non è valida.",
  "error.advanced.featureOff":
    "Questo strumento non è disponibile perché la funzione è disattivata. L'utente può attivarla in Impostazioni > Funzioni avanzate.",
  "error.advanced.browserUnsupported": "Questo server non supporta l'interruttore del browser. Aggiorna il server.",
  "error.advanced.browserOff": "Il browser è disattivato. L'utente può attivarlo in Impostazioni > Funzioni avanzate.",
} as const satisfies PartialTranslation<typeof source>;
