import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Cloud Sync 서버에 로그인하면 OpenBot Code에서 파일을 사용할 수 있어요.",
  "cloudSync.loadFailed": "OpenBot Code가 Cloud Sync 상태를 읽지 못했어요.",
  "cloudSync.actionFailed": "Cloud Sync 작업에 실패했어요.",
  "cloudSync.address.title": "서버 주소",
  "cloudSync.address.description": "Cloud Sync(Nextcloud) 서버의 주소예요.",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "계정",
  "cloudSync.account.description": "브라우저에서 서버의 로그인 페이지가 열려요.",
  "cloudSync.account.waiting": "브라우저에서 로그인을 마치세요.",
  "cloudSync.account.signedIn": "{account}(으)로 로그인했어요.",
  "cloudSync.account.expired": "서버가 저장된 로그인을 거부했어요. 다시 로그인하세요.",
  "cloudSync.signIn": "로그인",
  "cloudSync.signOut": "로그아웃",
  "cloudSync.cancel": "취소",
} as const satisfies PartialTranslation<typeof source>;
