import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Cloud Sync サーバーにサインインすると、OpenBot Code でファイルを使えます。",
  "cloudSync.loadFailed": "OpenBot Code は Cloud Sync の状態を読み取れませんでした。",
  "cloudSync.actionFailed": "Cloud Sync の操作に失敗しました。",
  "cloudSync.address.title": "サーバーのアドレス",
  "cloudSync.address.description": "Cloud Sync（Nextcloud）サーバーのアドレス。",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "アカウント",
  "cloudSync.account.description": "ブラウザーでサーバーのサインインページが開きます。",
  "cloudSync.account.waiting": "ブラウザーでサインインを完了してください。",
  "cloudSync.account.signedIn": "{account} としてサインイン中です。",
  "cloudSync.account.expired": "サーバーが保存済みのサインインを拒否しました。もう一度サインインしてください。",
  "cloudSync.signIn": "サインイン",
  "cloudSync.signOut": "サインアウト",
  "cloudSync.cancel": "キャンセル",
} as const satisfies PartialTranslation<typeof source>;
