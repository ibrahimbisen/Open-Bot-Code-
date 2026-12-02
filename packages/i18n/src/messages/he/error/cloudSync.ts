import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "יש להזין כתובת https תקינה של שרת Cloud Sync.",
  "error.cloudSync.unreachable": "OpenBot Code לא מצליח להגיע לשרת Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "שרת Cloud Sync שלח תשובה לא צפויה.",
  "error.cloudSync.signInExpired": "תוקף ההתחברות ל-Cloud Sync פג. יש להתחבר שוב.",
  "error.cloudSync.signInRefused": "שרת Cloud Sync דחה את ההתחברות.",
  "error.cloudSync.fileUnreadable": "לא ניתן לקרוא את קובץ ההתחברות ל-Cloud Sync. יש להתחבר שוב.",
  "error.cloudSync.revokeFailed":
    "התנתקת כאן, אבל השרת לא הסיר את סיסמת האפליקציה. יש להסיר אותה בהגדרות האבטחה של השרת.",
} as const satisfies PartialTranslation<typeof source>;
