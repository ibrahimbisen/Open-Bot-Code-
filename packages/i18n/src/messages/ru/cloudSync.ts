import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Войдите на свой сервер Cloud Sync, чтобы использовать файлы в OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code не удалось прочитать состояние Cloud Sync.",
  "cloudSync.actionFailed": "Действие Cloud Sync не выполнено.",
  "cloudSync.address.title": "Адрес сервера",
  "cloudSync.address.description": "Адрес вашего сервера Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Аккаунт",
  "cloudSync.account.description": "Браузер откроет страницу входа на сервер.",
  "cloudSync.account.waiting": "Завершите вход в браузере.",
  "cloudSync.account.signedIn": "Вы вошли как {account}.",
  "cloudSync.account.expired": "Сервер отклонил сохранённый вход. Войдите снова.",
  "cloudSync.signIn": "Войти",
  "cloudSync.signOut": "Выйти",
  "cloudSync.cancel": "Отмена",
} as const satisfies PartialTranslation<typeof source>;
