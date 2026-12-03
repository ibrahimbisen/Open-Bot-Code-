import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/advanced";

export const messages = {
  "error.advanced.unsupported": "Этот сервер не поддерживает переключатели расширенных функций. Обновите сервер.",
  "error.advanced.invalidChange": "Изменение расширенной функции недопустимо.",
  "error.advanced.featureOff":
    "Этот инструмент недоступен, потому что функция выключена. Пользователь может включить её в Настройки > Расширенные функции.",
  "error.advanced.browserUnsupported": "Этот сервер не поддерживает переключатель браузера. Обновите сервер.",
  "error.advanced.browserOff": "Браузер выключен. Пользователь может включить его в Настройки > Расширенные функции.",
} as const satisfies PartialTranslation<typeof source>;
