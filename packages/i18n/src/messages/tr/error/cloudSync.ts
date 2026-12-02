import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Cloud Sync sunucusunun geçerli bir https adresini girin.",
  "error.cloudSync.unreachable": "OpenBot Code, Cloud Sync sunucusuna ulaşamıyor.",
  "error.cloudSync.unexpectedAnswer": "Cloud Sync sunucusu beklenmeyen bir yanıt gönderdi.",
  "error.cloudSync.signInExpired": "Cloud Sync oturumunun süresi doldu. Yeniden oturum açın.",
  "error.cloudSync.signInRefused": "Cloud Sync sunucusu oturum açmayı reddetti.",
  "error.cloudSync.fileUnreadable": "Cloud Sync oturum dosyası okunamıyor. Yeniden oturum açın.",
  "error.cloudSync.revokeFailed":
    "Burada oturumunuz kapatıldı, ancak sunucu uygulama parolasını kaldırmadı. Sunucunun güvenlik ayarlarından kaldırın.",
} as const satisfies PartialTranslation<typeof source>;
