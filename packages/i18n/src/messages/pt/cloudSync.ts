import type { PartialTranslation } from "../../message";
import type { messages as source } from "../en/cloudSync";

export const messages = {
  "cloudSync.title": "Cloud Sync",
  "cloudSync.description": "Entre no seu servidor Cloud Sync para usar seus arquivos no OpenBot Code.",
  "cloudSync.loadFailed": "O OpenBot Code não conseguiu ler o estado do Cloud Sync.",
  "cloudSync.actionFailed": "A ação do Cloud Sync falhou.",
  "cloudSync.address.title": "Endereço do servidor",
  "cloudSync.address.description": "O endereço do seu servidor Cloud Sync (Nextcloud).",
  "cloudSync.address.placeholder": "https://cloud.example.com",
  "cloudSync.account.title": "Conta",
  "cloudSync.account.description": "Seu navegador abre a página de login do servidor.",
  "cloudSync.account.waiting": "Conclua o login no seu navegador.",
  "cloudSync.account.signedIn": "Conectado como {account}.",
  "cloudSync.account.expired": "O servidor recusou o login salvo. Entre novamente.",
  "cloudSync.signIn": "Entrar",
  "cloudSync.signOut": "Sair",
  "cloudSync.cancel": "Cancelar",
} as const satisfies PartialTranslation<typeof source>;
