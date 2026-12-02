import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "أدخل عنوان https صالحًا لخادم Cloud Sync.",
  "error.cloudSync.unreachable": "لا يستطيع OpenBot Code الوصول إلى خادم Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "أرسل خادم Cloud Sync ردًا غير متوقع.",
  "error.cloudSync.signInExpired": "انتهت صلاحية تسجيل الدخول إلى Cloud Sync. سجّل الدخول مرة أخرى.",
  "error.cloudSync.signInRefused": "رفض خادم Cloud Sync تسجيل الدخول.",
  "error.cloudSync.fileUnreadable": "ملف تسجيل الدخول إلى Cloud Sync غير قابل للقراءة. سجّل الدخول مرة أخرى.",
  "error.cloudSync.revokeFailed":
    "تم تسجيل خروجك هنا، لكن الخادم لم يُزل كلمة مرور التطبيق. أزلها من إعدادات الأمان في الخادم.",
} as const satisfies PartialTranslation<typeof source>;
