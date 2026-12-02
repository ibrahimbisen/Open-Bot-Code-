import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "登录你的 Cloud Sync 服务器，即可在 OpenBot Code 中使用你的文件。",
  "cloudSync.loadFailed": "OpenBot Code 无法读取 Cloud Sync 状态。",
  "cloudSync.actionFailed": "Cloud Sync 操作失败。",
  "cloudSync.address.title": "服务器地址",
  "cloudSync.address.description": "你的 Cloud Sync（Nextcloud）服务器的地址。",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "账号",
  "cloudSync.account.description": "浏览器会打开服务器的登录页面。",
  "cloudSync.account.waiting": "在浏览器中完成登录。",
  "cloudSync.account.signedIn": "已登录为 {account}。",
  "cloudSync.account.expired": "服务器拒绝了已保存的登录。重新登录。",
  "cloudSync.signIn": "登录",
  "cloudSync.signOut": "退出登录",
  "cloudSync.cancel": "取消",
} as const satisfies PartialTranslation<typeof source>;
