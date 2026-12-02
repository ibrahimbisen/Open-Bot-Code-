import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/livePages/share";

export const messages = {
  "livePages.share.action": "Compartilhar",
  "livePages.share.title": "Compartilhar {name}",
  "livePages.share.description": "Pessoas e grupos no seu servidor Cloud Sync podem abrir esta página ao vivo.",
  "livePages.share.ownerNote":
    "Esta página ao vivo é de {owner}. Você só pode compartilhá-la se o proprietário permitir.",
  "livePages.share.search": "Buscar pessoas ou grupos",
  "livePages.share.searchHint": "Digite pelo menos dois caracteres.",
  "livePages.share.searching": "Buscando…",
  "livePages.share.results": "Resultados da busca",
  "livePages.share.add": "Adicionar {name}",
  "livePages.share.newAccess": "Acesso para novas pessoas",
  "livePages.share.access": "Quem tem acesso",
  "livePages.share.empty": "Ainda não compartilhada.",
  "livePages.share.permission": "Acesso de {name}",
  "livePages.share.canView": "Pode ver",
  "livePages.share.canEdit": "Pode editar",
  "livePages.share.group": "Grupo",
  "livePages.share.link": "Link público",
  "livePages.share.email": "Link por e-mail",
  "livePages.share.other": "Outro acesso",
  "livePages.share.readOnly": "Você só pode alterar isso no Cloud Sync.",
  "livePages.share.remove": "Remover {name}",
  "livePages.share.removeTitle": "Remover o acesso de {name}?",
  "livePages.share.removeDescription": "{name} não poderá mais abrir esta página ao vivo por este compartilhamento.",
  "livePages.share.loadFailed": "O OpenBot Code não conseguiu ler quem tem acesso.",
  "livePages.share.searchFailed": "A busca falhou.",
  "livePages.share.actionFailed": "A alteração do compartilhamento falhou.",
} as const satisfies PartialTranslation<typeof source>;
