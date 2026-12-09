import { type MockServer, sendJson, startMock } from "./http";

export const TELEGRAM_TOKEN = "123456789:AAE2eFakeTokenForMockServerOnly000000";
export const TELEGRAM_CHAT_ID = -1_001_234_567_890;
export const TELEGRAM_CHAT_TITLE = "E2E mock chat";

export interface TelegramCall {
  method: string;
  token: string;
  body: string;
}

export interface TelegramMock extends MockServer {
  calls: TelegramCall[];
  sent: string[];
}

interface TelegramBody {
  text?: string;
}

function messageText(body: string): string {
  if (body.trim().startsWith("{")) {
    const parsed: TelegramBody | null = JSON.parse(body);
    return typeof parsed?.text === "string" ? parsed.text : "";
  }
  return new URLSearchParams(body).get("text") ?? "";
}

export async function startTelegramMock(): Promise<TelegramMock> {
  const calls: TelegramCall[] = [];
  const sent: string[] = [];
  let updateId = 1000;
  let messageId = 10;
  const chat = { id: TELEGRAM_CHAT_ID, type: "supergroup", title: TELEGRAM_CHAT_TITLE };
  const server = await startMock(async (request, body, response) => {
    const match = /^\/bot([^/]+)\/([A-Za-z]+)/u.exec(request.url ?? "");
    if (!match?.[1] || !match[2])
      return sendJson(response, 404, { ok: false, error_code: 404, description: "Not Found" });
    const [, token, method] = match;
    calls.push({ method, token, body });
    if (token !== TELEGRAM_TOKEN) {
      return sendJson(response, 401, { ok: false, error_code: 401, description: "Unauthorized" });
    }
    const text = messageText(body);
    switch (method) {
      case "getMe":
        return sendJson(response, 200, {
          ok: true,
          result: { id: 123_456_789, is_bot: true, first_name: "E2E Bot", username: "e2e_mock_bot" },
        });
      case "getWebhookInfo":
        return sendJson(response, 200, { ok: true, result: { url: "", pending_update_count: 0 } });
      case "deleteWebhook":
        return sendJson(response, 200, { ok: true, result: true });
      case "getUpdates": {
        updateId += 1;
        const first = updateId === 1001;
        const result = first
          ? [
              {
                update_id: updateId,
                my_chat_member: {
                  chat,
                  from: { id: 42, is_bot: false, first_name: "Tester" },
                  date: Math.floor(Date.now() / 1000),
                  old_chat_member: { status: "left", user: { id: 123_456_789, is_bot: true, first_name: "E2E Bot" } },
                  new_chat_member: {
                    status: "administrator",
                    user: { id: 123_456_789, is_bot: true, first_name: "E2E Bot" },
                  },
                },
              },
            ]
          : [];
        if (!first) await new Promise((done) => setTimeout(done, 500));
        return sendJson(response, 200, { ok: true, result });
      }
      case "getChat":
        return sendJson(response, 200, { ok: true, result: chat });
      case "sendMessage":
      case "editMessageText": {
        sent.push(text);
        messageId += 1;
        return sendJson(response, 200, {
          ok: true,
          result: { message_id: messageId, chat, date: Math.floor(Date.now() / 1000), text },
        });
      }
      default:
        return sendJson(response, 200, { ok: true, result: true });
    }
  });
  return { ...server, calls, sent };
}
