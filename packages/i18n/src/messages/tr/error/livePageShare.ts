import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Canlı sayfaları paylaşmak için Cloud Sync'te oturum aç.",
  "error.livePageShare.unauthorized":
    "Cloud Sync oturumu artık geçerli değil. Canlı sayfaları paylaşmak için yeniden oturum aç.",
  "error.livePageShare.unreachable": "OpenBot Code, paylaşım için Cloud Sync sunucusuna ulaşamıyor. Yeniden dene.",
  "error.livePageShare.unexpectedAnswer": "Cloud Sync sunucusu paylaşım hakkında beklenmeyen bir yanıt gönderdi.",
  "error.livePageShare.refused": "Cloud Sync sunucusu bu paylaşım isteğini reddetti.",
  "error.livePageShare.notAllowed": "Bu canlı sayfayı paylaşamazsın. Sahibine sor.",
  "error.livePageShare.editNotAllowed":
    "Bu canlı sayfayı yalnızca görüntüleyebildiğin için başkalarının düzenlemesine izin veremezsin.",
  "error.livePageShare.pageMissing": "Bu canlı sayfa artık Cloud Sync sunucusunda yok.",
  "error.livePageShare.personMissing": "Cloud Sync sunucusu bu kişi veya grupla paylaşamıyor.",
  "error.livePageShare.alreadyShared": "Bu kişi veya grubun canlı sayfaya zaten erişimi var.",
  "error.livePageShare.shareMissing": "Canlı sayfaya bu erişim artık yok.",
  "error.livePageShare.notChangeable": "Canlı sayfaya bu erişimi değiştiremezsin.",
} as const satisfies PartialTranslation<typeof source>;
