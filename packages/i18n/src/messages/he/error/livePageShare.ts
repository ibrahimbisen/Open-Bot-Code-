import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "יש להתחבר ל-Cloud Sync כדי לשתף דפים חיים.",
  "error.livePageShare.unauthorized": "ההתחברות ל-Cloud Sync אינה תקפה עוד. יש להתחבר שוב כדי לשתף דפים חיים.",
  "error.livePageShare.unreachable": "ל-OpenBot Code אין גישה לשרת Cloud Sync לצורך שיתוף. יש לנסות שוב.",
  "error.livePageShare.unexpectedAnswer": "שרת Cloud Sync שלח תשובה לא צפויה בנושא השיתוף.",
  "error.livePageShare.refused": "שרת Cloud Sync סירב לבקשת השיתוף.",
  "error.livePageShare.notAllowed": "אין לך הרשאה לשתף את הדף החי הזה. אפשר לפנות לבעלים.",
  "error.livePageShare.editNotAllowed": "אין לך הרשאה לאפשר לאחרים לערוך את הדף החי הזה, כי יש לך הרשאת צפייה בלבד.",
  "error.livePageShare.pageMissing": "הדף החי הזה כבר לא נמצא בשרת Cloud Sync.",
  "error.livePageShare.personMissing": "שרת Cloud Sync לא יכול לשתף עם האדם או הקבוצה האלה.",
  "error.livePageShare.alreadyShared": "לאדם או לקבוצה האלה כבר יש גישה לדף החי.",
  "error.livePageShare.shareMissing": "הגישה הזו לדף החי כבר לא קיימת.",
  "error.livePageShare.notChangeable": "אין לך הרשאה לשנות את הגישה הזו לדף החי.",
} as const satisfies PartialTranslation<typeof source>;
