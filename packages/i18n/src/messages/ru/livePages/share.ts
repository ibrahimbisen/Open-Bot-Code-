import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Поделиться",
  "livePages.share.title": "Поделиться: {name}",
  "livePages.share.description": "Люди и группы на вашем сервере Cloud Sync могут открывать эту живую страницу.",
  "livePages.share.ownerNote":
    "Владелец этой живой страницы: {owner}. Вы можете делиться ею, только если владелец это разрешил.",
  "livePages.share.search": "Найти людей или группы",
  "livePages.share.searchHint": "Введите не менее двух символов.",
  "livePages.share.searching": "Поиск…",
  "livePages.share.results": "Результаты поиска",
  "livePages.share.add": "Добавить: {name}",
  "livePages.share.newAccess": "Доступ для новых людей",
  "livePages.share.access": "У кого есть доступ",
  "livePages.share.empty": "Пока ни с кем не поделились.",
  "livePages.share.permission": "Доступ: {name}",
  "livePages.share.canView": "Просмотр",
  "livePages.share.canEdit": "Правка",
  "livePages.share.group": "Группа",
  "livePages.share.link": "Публичная ссылка",
  "livePages.share.email": "Ссылка по почте",
  "livePages.share.other": "Другой доступ",
  "livePages.share.readOnly": "Это можно изменить только в Cloud Sync.",
  "livePages.share.remove": "Удалить: {name}",
  "livePages.share.removeTitle": "Убрать доступ: {name}?",
  "livePages.share.removeDescription": "{name} больше не сможет открыть эту живую страницу через этот доступ.",
  "livePages.share.loadFailed": "OpenBot Code не удалось узнать, у кого есть доступ.",
  "livePages.share.searchFailed": "Не удалось выполнить поиск.",
  "livePages.share.actionFailed": "Не удалось изменить доступ.",
} as const satisfies PartialTranslation<typeof source>;
