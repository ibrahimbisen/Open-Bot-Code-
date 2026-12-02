import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "ライブページを共有するには Cloud Sync にサインインしてください。",
  "error.livePageShare.unauthorized":
    "Cloud Sync のサインインは無効になりました。ライブページを共有するには、もう一度サインインしてください。",
  "error.livePageShare.unreachable":
    "OpenBot Code は共有のために Cloud Sync サーバーに接続できません。もう一度お試しください。",
  "error.livePageShare.unexpectedAnswer": "Cloud Sync サーバーから共有に関する予期しない応答がありました。",
  "error.livePageShare.refused": "Cloud Sync サーバーがこの共有リクエストを拒否しました。",
  "error.livePageShare.notAllowed": "このライブページは共有できません。所有者に確認してください。",
  "error.livePageShare.editNotAllowed": "このライブページは表示のみ可能なため、他の人に編集を許可できません。",
  "error.livePageShare.pageMissing": "このライブページは Cloud Sync サーバーにもうありません。",
  "error.livePageShare.personMissing": "Cloud Sync サーバーはこのユーザーまたはグループと共有できません。",
  "error.livePageShare.alreadyShared": "このユーザーまたはグループはすでにライブページにアクセスできます。",
  "error.livePageShare.shareMissing": "ライブページへのこのアクセス権はもうありません。",
  "error.livePageShare.notChangeable": "ライブページへのこのアクセス権は変更できません。",
} as const satisfies PartialTranslation<typeof source>;
