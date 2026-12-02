import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "יש להתחבר לשרת Cloud Sync כדי להשתמש בקבצים שלך ב-OpenBot Code.",
  "cloudSync.loadFailed": "OpenBot Code לא הצליח לקרוא את המצב של Cloud Sync.",
  "cloudSync.actionFailed": "הפעולה ב-Cloud Sync נכשלה.",
  "cloudSync.address.title": "כתובת השרת",
  "cloudSync.address.description": "הכתובת של שרת Cloud Sync (Nextcloud) שלך.",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "חשבון",
  "cloudSync.account.description": "הדפדפן שלך פותח את דף ההתחברות של השרת.",
  "cloudSync.account.waiting": "יש להשלים את ההתחברות בדפדפן.",
  "cloudSync.account.signedIn": "מחובר כ-{account}.",
  "cloudSync.account.expired": "השרת דחה את ההתחברות השמורה. יש להתחבר שוב.",
  "cloudSync.signIn": "התחברות",
  "cloudSync.signOut": "התנתקות",
  "cloudSync.cancel": "ביטול",
} as const satisfies PartialTranslation<typeof source>;
