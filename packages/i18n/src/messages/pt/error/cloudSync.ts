import type { PartialTranslation } from "../../../message";
import type { messages as source } from "../../en/error/cloudSync";

export const messages = {
  "error.cloudSync.addressInvalid": "Digite um endereço https válido do servidor Cloud Sync.",
  "error.cloudSync.unreachable": "O OpenBot Code não consegue acessar o servidor Cloud Sync.",
  "error.cloudSync.unexpectedAnswer": "O servidor Cloud Sync enviou uma resposta inesperada.",
  "error.cloudSync.signInExpired": "O login do Cloud Sync expirou. Entre novamente.",
  "error.cloudSync.signInRefused": "O servidor Cloud Sync recusou o login.",
  "error.cloudSync.fileUnreadable": "O arquivo de login do Cloud Sync está ilegível. Entre novamente.",
  "error.cloudSync.revokeFailed":
    "Você saiu aqui, mas o servidor não removeu a senha do aplicativo. Remova-a nas configurações de segurança do servidor.",
} as const satisfies PartialTranslation<typeof source>;
