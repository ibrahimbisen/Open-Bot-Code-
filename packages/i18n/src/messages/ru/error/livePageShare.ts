import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Войдите в Cloud Sync, чтобы делиться живыми страницами.",
  "error.livePageShare.unauthorized":
    "Вход в Cloud Sync больше не действителен. Войдите снова, чтобы делиться живыми страницами.",
  "error.livePageShare.unreachable":
    "OpenBot Code не может связаться с сервером Cloud Sync для общего доступа. Повторите попытку.",
  "error.livePageShare.unexpectedAnswer": "Сервер Cloud Sync прислал неожиданный ответ об общем доступе.",
  "error.livePageShare.refused": "Сервер Cloud Sync отклонил этот запрос общего доступа.",
  "error.livePageShare.notAllowed": "Вы не можете делиться этой живой страницей. Обратитесь к владельцу.",
  "error.livePageShare.editNotAllowed":
    "Вы не можете разрешить другим редактировать эту живую страницу, так как можете только просматривать её.",
  "error.livePageShare.pageMissing": "Этой живой страницы больше нет на сервере Cloud Sync.",
  "error.livePageShare.personMissing": "Сервер Cloud Sync не может открыть доступ этому пользователю или группе.",
  "error.livePageShare.alreadyShared": "У этого пользователя или группы уже есть доступ к живой странице.",
  "error.livePageShare.shareMissing": "Этого доступа к живой странице больше нет.",
  "error.livePageShare.notChangeable": "Вы не можете изменить этот доступ к живой странице.",
} as const satisfies PartialTranslation<typeof source>;
