import { z } from "zod";
import type { RemoteFileTransport } from "./remote-file-transfer-client";

const REQUEST_TIMEOUT_MS = 120_000;
const resultSchema = z.object({
  source: z.literal("codebot-moonlight"),
  type: z.literal("file-fetch-result"),
  sessionId: z.string(),
  id: z.string(),
  status: z.number(),
  body: z.string(),
});

export function createFrameFileBridge(options: {
  target: () => { window: Window; origin: string } | null;
  sessionId: () => string | undefined;
}): { transport: RemoteFileTransport; receive: (data: unknown) => boolean; reset: () => void } {
  const waiting = new Map<string, (answer: { status: number; body: string }) => void>();
  let counter = 0;
  const transport: RemoteFileTransport = (request) =>
    new Promise((resolve) => {
      const target = options.target();
      if (!target || request.signal?.aborted) return resolve({ status: 0, body: "" });
      counter += 1;
      const id = `file-${counter}-${Math.random().toString(36).slice(2)}`;
      const finish = (answer: { status: number; body: string }) => {
        if (!waiting.delete(id)) return;
        clearTimeout(timer);
        request.signal?.removeEventListener("abort", abort);
        resolve(answer);
      };
      const abort = () => {
        target.window.postMessage({ source: "codebot", type: "file-fetch-cancel", id }, target.origin);
        finish({ status: 0, body: "" });
      };
      const timer = setTimeout(abort, REQUEST_TIMEOUT_MS);
      waiting.set(id, finish);
      request.signal?.addEventListener("abort", abort, { once: true });
      target.window.postMessage(
        {
          source: "codebot",
          type: "file-fetch",
          id,
          method: request.method,
          path: request.path,
          ...(request.body === undefined ? {} : { body: request.body }),
          ...(request.contentType === undefined ? {} : { contentType: request.contentType }),
        },
        target.origin,
      );
    });
  const receive = (data: unknown): boolean => {
    const message = resultSchema.safeParse(data);
    if (!message.success) return false;
    if (message.data.sessionId === options.sessionId()) {
      waiting.get(message.data.id)?.({ status: message.data.status, body: message.data.body });
    }
    return true;
  };
  const reset = () => {
    for (const finish of [...waiting.values()]) finish({ status: 0, body: "" });
  };
  return { transport, receive, reset };
}
