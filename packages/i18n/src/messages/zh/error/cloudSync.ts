import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "输入有效的 Cloud Sync 服务器 https 地址。",
  "error.cloudSync.unreachable": "OpenBot Code 无法连接 Cloud Sync 服务器。",
  "error.cloudSync.unexpectedAnswer": "Cloud Sync 服务器返回了意外的响应。",
  "error.cloudSync.signInExpired": "Cloud Sync 登录已过期。重新登录。",
  "error.cloudSync.signInRefused": "Cloud Sync 服务器拒绝了登录。",
  "error.cloudSync.fileUnreadable": "无法读取 Cloud Sync 登录文件。重新登录。",
  "error.cloudSync.revokeFailed": "你已在此退出登录，但服务器没有移除应用密码。在服务器的安全设置中移除它。",
} as const satisfies PartialTranslation<typeof source>;
