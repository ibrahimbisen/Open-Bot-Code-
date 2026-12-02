import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "登录 Cloud Sync 后才能共享实时页面。",
  "error.livePageShare.unauthorized": "Cloud Sync 登录已失效。重新登录后才能共享实时页面。",
  "error.livePageShare.unreachable": "OpenBot Code 无法连接 Cloud Sync 服务器进行共享。重试一次。",
  "error.livePageShare.unexpectedAnswer": "Cloud Sync 服务器返回了意外的共享响应。",
  "error.livePageShare.refused": "Cloud Sync 服务器拒绝了此共享请求。",
  "error.livePageShare.notAllowed": "你无权共享此实时页面。联系所有者。",
  "error.livePageShare.editNotAllowed": "你只能查看此实时页面，因此无法允许他人编辑。",
  "error.livePageShare.pageMissing": "此实时页面已不在 Cloud Sync 服务器上。",
  "error.livePageShare.personMissing": "Cloud Sync 服务器无法与此用户或群组共享。",
  "error.livePageShare.alreadyShared": "此用户或群组已经可以访问该实时页面。",
  "error.livePageShare.shareMissing": "对该实时页面的此访问权限已不存在。",
  "error.livePageShare.notChangeable": "你无权更改对该实时页面的此访问权限。",
} as const satisfies PartialTranslation<typeof source>;
