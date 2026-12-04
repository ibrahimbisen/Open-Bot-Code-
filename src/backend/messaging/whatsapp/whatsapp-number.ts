import type { WhatsAppConnectionHandle } from "./whatsapp-runtime";

export const WHATSAPP_DIRECT_THREAD = "dm";
export const WHATSAPP_HISTORY_KEEP_MS = 90 * 24 * 60 * 60_000;

const GROUP_DOMAIN = "@g.us";

export interface WhatsAppIdentity {
  number: string;
  lid: string | null;
}

export interface WhatsAppCredentials {
  storeId: string;
  storeKey: Uint8Array;
  ownNumber: boolean;
  workingMessage: boolean;
  statusReactions: boolean;
}

export function whatsAppCredentials(values: Record<string, string>): WhatsAppCredentials {
  return {
    storeId: values.storeId ?? "",
    storeKey: Buffer.from(values.whatsappStoreKey ?? "", "base64"),
    ownNumber: values.ownNumber !== "0",
    workingMessage: values.workingMessage !== "0",
    statusReactions: values.statusReactions !== "0",
  };
}

export function whatsAppIdentity(handle: WhatsAppConnectionHandle): WhatsAppIdentity | null {
  const me = handle.store.creds.me;
  const number = me?.id ? userPart(me.id) : null;
  if (!number) return null;
  return { number, lid: me?.lid ? `${userPart(me.lid)}@lid` : null };
}

export function maskedNumber(number: string): string {
  return number.length <= 4 ? number : `+${"•".repeat(Math.max(0, number.length - 4))}${number.slice(-4)}`;
}

export function userJid(number: string): string {
  return `${number}@s.whatsapp.net`;
}

export function userPart(jid: string): string | null {
  return jid.split("@")[0]?.split(":")[0] ?? null;
}

export function whatsAppDirectChat(chatJid: string): { userId: string; threadKey: string } | null {
  if (chatJid.endsWith(GROUP_DOMAIN)) return null;
  const userId = userPart(chatJid);
  return userId ? { userId, threadKey: WHATSAPP_DIRECT_THREAD } : null;
}

export function whatsAppMention(userId: string): string {
  return /^[0-9]+$/u.test(userId) ? `@${userId}` : userId;
}
