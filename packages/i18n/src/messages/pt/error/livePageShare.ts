import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/livePageShare";

export const messages = {
  "error.livePageShare.signedOut": "Entre no Cloud Sync para compartilhar páginas ao vivo.",
  "error.livePageShare.unauthorized":
    "O login do Cloud Sync não é mais válido. Entre novamente para compartilhar páginas ao vivo.",
  "error.livePageShare.unreachable":
    "O OpenBot Code não consegue acessar o servidor Cloud Sync para compartilhar. Tente novamente.",
  "error.livePageShare.unexpectedAnswer":
    "O servidor Cloud Sync enviou uma resposta inesperada sobre o compartilhamento.",
  "error.livePageShare.refused": "O servidor Cloud Sync recusou esta solicitação de compartilhamento.",
  "error.livePageShare.notAllowed": "Você não pode compartilhar esta página ao vivo. Fale com o proprietário.",
  "error.livePageShare.editNotAllowed":
    "Você não pode permitir que outros editem esta página ao vivo, porque só pode vê-la.",
  "error.livePageShare.pageMissing": "Esta página ao vivo não está mais no servidor Cloud Sync.",
  "error.livePageShare.personMissing": "O servidor Cloud Sync não pode compartilhar com esta pessoa ou grupo.",
  "error.livePageShare.alreadyShared": "Esta pessoa ou grupo já tem acesso à página ao vivo.",
  "error.livePageShare.shareMissing": "Este acesso à página ao vivo não existe mais.",
  "error.livePageShare.notChangeable": "Você não pode alterar este acesso à página ao vivo.",
} as const satisfies PartialTranslation<typeof source>;
