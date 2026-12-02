import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Cloud Sync 서버의 올바른 https 주소를 입력하세요.",
  "error.cloudSync.unreachable": "OpenBot Code가 Cloud Sync 서버에 연결할 수 없어요.",
  "error.cloudSync.unexpectedAnswer": "Cloud Sync 서버가 예상하지 못한 응답을 보냈어요.",
  "error.cloudSync.signInExpired": "Cloud Sync 로그인이 만료됐어요. 다시 로그인하세요.",
  "error.cloudSync.signInRefused": "Cloud Sync 서버가 로그인을 거부했어요.",
  "error.cloudSync.fileUnreadable": "Cloud Sync 로그인 파일을 읽을 수 없어요. 다시 로그인하세요.",
  "error.cloudSync.revokeFailed":
    "여기서는 로그아웃했지만 서버가 앱 비밀번호를 삭제하지 않았어요. 서버의 보안 설정에서 삭제하세요.",
} as const satisfies PartialTranslation<typeof source>;
