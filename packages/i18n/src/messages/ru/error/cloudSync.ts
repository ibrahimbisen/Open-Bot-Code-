import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Введите правильный https-адрес сервера Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code не может связаться с сервером Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "Сервер Cloud Sync прислал неожиданный ответ.",
  "error.cloudSync.signInExpired": "Срок входа в Cloud Sync истёк. Войдите снова.",
  "error.cloudSync.signInRefused": "Сервер Cloud Sync отклонил вход.",
  "error.cloudSync.fileUnreadable": "Не удаётся прочитать файл входа Cloud Sync. Войдите снова.",
  "error.cloudSync.revokeFailed":
    "Вы вышли здесь, но сервер не удалил пароль приложения. Удалите его в настройках безопасности сервера.",
} as const satisfies PartialTranslation<typeof source>;
