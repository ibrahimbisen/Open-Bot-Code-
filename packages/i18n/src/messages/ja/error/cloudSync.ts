import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Cloud Sync サーバーの有効な https アドレスを入力してください。",
  "error.cloudSync.unreachable": "OpenBot Code は Cloud Sync サーバーに接続できません。",
  "error.cloudSync.unexpectedAnswer": "Cloud Sync サーバーから予期しない応答がありました。",
  "error.cloudSync.signInExpired": "Cloud Sync のサインインの有効期限が切れました。もう一度サインインしてください。",
  "error.cloudSync.signInRefused": "Cloud Sync サーバーがサインインを拒否しました。",
  "error.cloudSync.fileUnreadable": "Cloud Sync のサインインファイルを読み取れません。もう一度サインインしてください。",
  "error.cloudSync.revokeFailed":
    "ここではサインアウトしましたが、サーバーはアプリパスワードを削除しませんでした。サーバーのセキュリティ設定で削除してください。",
} as const satisfies PartialTranslation<typeof source>;
