import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Condividi",
  "livePages.share.title": "Condividi {name}",
  "livePages.share.description": "Le persone e i gruppi sul tuo server Cloud Sync possono aprire questa pagina live.",
  "livePages.share.ownerNote":
    "Questa pagina live è di {owner}. Puoi condividerla solo se il proprietario lo consente.",
  "livePages.share.search": "Cerca persone o gruppi",
  "livePages.share.searchHint": "Scrivi almeno due caratteri.",
  "livePages.share.searching": "Ricerca…",
  "livePages.share.results": "Risultati della ricerca",
  "livePages.share.add": "Aggiungi {name}",
  "livePages.share.newAccess": "Accesso per nuove persone",
  "livePages.share.access": "Chi ha accesso",
  "livePages.share.empty": "Non ancora condivisa.",
  "livePages.share.permission": "Accesso di {name}",
  "livePages.share.canView": "Può vedere",
  "livePages.share.canEdit": "Può modificare",
  "livePages.share.group": "Gruppo",
  "livePages.share.link": "Link pubblico",
  "livePages.share.email": "Link via e-mail",
  "livePages.share.other": "Altra condivisione",
  "livePages.share.readOnly": "Puoi modificarlo solo in Cloud Sync.",
  "livePages.share.remove": "Rimuovi {name}",
  "livePages.share.removeTitle": "Rimuovere l'accesso di {name}?",
  "livePages.share.removeDescription": "{name} non potrà più aprire questa pagina live con questa condivisione.",
  "livePages.share.loadFailed": "OpenBot Code non ha potuto leggere chi ha accesso.",
  "livePages.share.searchFailed": "La ricerca non è riuscita.",
  "livePages.share.actionFailed": "La modifica della condivisione non è riuscita.",
} as const satisfies PartialTranslation<typeof source>;
