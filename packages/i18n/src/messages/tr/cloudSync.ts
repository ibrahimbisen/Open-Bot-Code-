import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Dosyalarınızı OpenBot Code’da kullanmak için Cloud Sync sunucunuzda oturum açın.",
  "cloudSync.loadFailed": "OpenBot Code, Cloud Sync durumunu okuyamadı.",
  "cloudSync.actionFailed": "Cloud Sync işlemi başarısız oldu.",
  "cloudSync.address.title": "Sunucu adresi",
  "cloudSync.address.description": "Cloud Sync (Nextcloud) sunucunuzun adresi.",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Hesap",
  "cloudSync.account.description": "Tarayıcınız sunucunun oturum açma sayfasını açar.",
  "cloudSync.account.waiting": "Oturum açmayı tarayıcınızda tamamlayın.",
  "cloudSync.account.signedIn": "{account} olarak oturum açıldı.",
  "cloudSync.account.expired": "Sunucu kayıtlı oturumu reddetti. Yeniden oturum açın.",
  "cloudSync.signIn": "Oturum aç",
  "cloudSync.signOut": "Oturumu kapat",
  "cloudSync.cancel": "İptal",
} as const satisfies PartialTranslation<typeof source>;
