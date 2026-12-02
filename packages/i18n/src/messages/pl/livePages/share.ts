import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Udostępnij",
  "livePages.share.title": "Udostępnij: {name}",
  "livePages.share.description": "Osoby i grupy na Twoim serwerze Cloud Sync mogą otworzyć tę stronę na żywo.",
  "livePages.share.ownerNote":
    "Właścicielem tej strony na żywo jest {owner}. Możesz ją udostępnić tylko za zgodą właściciela.",
  "livePages.share.search": "Szukaj osób lub grup",
  "livePages.share.searchHint": "Wpisz co najmniej dwa znaki.",
  "livePages.share.searching": "Wyszukiwanie…",
  "livePages.share.results": "Wyniki wyszukiwania",
  "livePages.share.add": "Dodaj: {name}",
  "livePages.share.newAccess": "Dostęp dla nowych osób",
  "livePages.share.access": "Kto ma dostęp",
  "livePages.share.empty": "Jeszcze nikomu nie udostępniono.",
  "livePages.share.permission": "Dostęp: {name}",
  "livePages.share.canView": "Wyświetlanie",
  "livePages.share.canEdit": "Edycja",
  "livePages.share.group": "Grupa",
  "livePages.share.link": "Link publiczny",
  "livePages.share.email": "Link e-mail",
  "livePages.share.other": "Inne udostępnienie",
  "livePages.share.readOnly": "Możesz to zmienić tylko w Cloud Sync.",
  "livePages.share.remove": "Usuń: {name}",
  "livePages.share.removeTitle": "Usunąć dostęp: {name}?",
  "livePages.share.removeDescription": "{name} nie otworzy już tej strony na żywo przez to udostępnienie.",
  "livePages.share.loadFailed": "OpenBot Code nie mógł odczytać, kto ma dostęp.",
  "livePages.share.searchFailed": "Wyszukiwanie nie powiodło się.",
  "livePages.share.actionFailed": "Zmiana udostępniania nie powiodła się.",
} as const satisfies PartialTranslation<typeof source>;
