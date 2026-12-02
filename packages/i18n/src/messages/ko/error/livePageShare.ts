import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "라이브 페이지를 공유하려면 Cloud Sync에 로그인하세요.",
  "error.livePageShare.unauthorized":
    "Cloud Sync 로그인이 더 이상 유효하지 않아요. 라이브 페이지를 공유하려면 다시 로그인하세요.",
  "error.livePageShare.unreachable": "OpenBot Code가 공유를 위해 Cloud Sync 서버에 연결할 수 없어요. 다시 시도하세요.",
  "error.livePageShare.unexpectedAnswer": "Cloud Sync 서버가 공유에 대해 예상치 못한 응답을 보냈어요.",
  "error.livePageShare.refused": "Cloud Sync 서버가 이 공유 요청을 거부했어요.",
  "error.livePageShare.notAllowed": "이 라이브 페이지를 공유할 수 없어요. 소유자에게 문의하세요.",
  "error.livePageShare.editNotAllowed": "이 라이브 페이지를 볼 수만 있어서 다른 사람에게 편집을 허용할 수 없어요.",
  "error.livePageShare.pageMissing": "이 라이브 페이지는 더 이상 Cloud Sync 서버에 없어요.",
  "error.livePageShare.personMissing": "Cloud Sync 서버가 이 사용자 또는 그룹과 공유할 수 없어요.",
  "error.livePageShare.alreadyShared": "이 사용자 또는 그룹은 이미 라이브 페이지에 접근할 수 있어요.",
  "error.livePageShare.shareMissing": "라이브 페이지에 대한 이 권한은 더 이상 없어요.",
  "error.livePageShare.notChangeable": "라이브 페이지에 대한 이 권한을 변경할 수 없어요.",
} as const satisfies PartialTranslation<typeof source>;
