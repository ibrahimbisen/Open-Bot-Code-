import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "سجّل الدخول إلى خادم Cloud Sync لاستخدام ملفاتك في OpenBot Code.",
  "cloudSync.loadFailed": "تعذّر على OpenBot Code قراءة حالة Cloud Sync.",
  "cloudSync.actionFailed": "فشل إجراء Cloud Sync.",
  "cloudSync.address.title": "عنوان الخادم",
  "cloudSync.address.description": "عنوان خادم Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "الحساب",
  "cloudSync.account.description": "يفتح متصفحك صفحة تسجيل الدخول إلى الخادم.",
  "cloudSync.account.waiting": "أكمل تسجيل الدخول في متصفحك.",
  "cloudSync.account.signedIn": "تم تسجيل الدخول باسم {account}.",
  "cloudSync.account.expired": "رفض الخادم تسجيل الدخول المحفوظ. سجّل الدخول مرة أخرى.",
  "cloudSync.signIn": "تسجيل الدخول",
  "cloudSync.signOut": "تسجيل الخروج",
  "cloudSync.cancel": "إلغاء",
} as const satisfies PartialTranslation<typeof source>;
