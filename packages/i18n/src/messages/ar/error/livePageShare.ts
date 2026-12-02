import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "سجّل الدخول إلى Cloud Sync لمشاركة الصفحات الحية.",
  "error.livePageShare.unauthorized":
    "لم يعد تسجيل الدخول إلى Cloud Sync صالحًا. سجّل الدخول مرة أخرى لمشاركة الصفحات الحية.",
  "error.livePageShare.unreachable": "يتعذر على OpenBot Code الوصول إلى خادم Cloud Sync للمشاركة. حاول مرة أخرى.",
  "error.livePageShare.unexpectedAnswer": "أرسل خادم Cloud Sync ردًا غير متوقع بشأن المشاركة.",
  "error.livePageShare.refused": "رفض خادم Cloud Sync طلب المشاركة هذا.",
  "error.livePageShare.notAllowed": "لا يمكنك مشاركة هذه الصفحة الحية. اسأل مالكها.",
  "error.livePageShare.editNotAllowed": "لا يمكنك السماح للآخرين بتعديل هذه الصفحة الحية لأنه يمكنك عرضها فقط.",
  "error.livePageShare.pageMissing": "لم تعد هذه الصفحة الحية موجودة على خادم Cloud Sync.",
  "error.livePageShare.personMissing": "لا يمكن لخادم Cloud Sync المشاركة مع هذا الشخص أو هذه المجموعة.",
  "error.livePageShare.alreadyShared": "لدى هذا الشخص أو هذه المجموعة وصول إلى الصفحة الحية بالفعل.",
  "error.livePageShare.shareMissing": "لم يعد هذا الوصول إلى الصفحة الحية موجودًا.",
  "error.livePageShare.notChangeable": "لا يمكنك تغيير هذا الوصول إلى الصفحة الحية.",
} as const satisfies PartialTranslation<typeof source>;
