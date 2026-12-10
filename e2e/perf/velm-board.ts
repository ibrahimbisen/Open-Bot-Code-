/** A small Velm board: 12 sticky notes, made through velmd's Miro clipboard import (`POST /api/v1/import`). */
export function stickyClipboard(count = 12): string {
  const objects = Array.from({ length: count }, (_, index) => ({
    id: index,
    type: 14,
    widgetData: {
      type: "sticker",
      json: {
        _position: { offsetPx: { x: (index % 4) * 260, y: Math.floor(index / 4) * 280 }, schema: "canvasOffsetPx" },
        size: { width: 199, height: 228 },
        text: `<p>Note ${index + 1}</p><p>RAM measurement</p>`,
        style: '{"fs":0,"fsa":1,"ffn":"Noto Sans","ta":"c","lh":1.36,"sbc":16775070}',
      },
    },
  }));
  const payload = JSON.stringify({ boardId: "7t3vC4IWfus=", version: 2, data: { objects } });
  const shifted = Buffer.from(Buffer.from(payload, "utf8").map((byte) => (byte - 197) & 0xff));
  return `<span data-meta="&lt;--(miro-data-v1)${shifted.toString("base64")}(/miro-data-v1)--&gt;"></span>`;
}

export interface ImportedBoard {
  id: string;
  title: string;
  items: number;
}

export async function importSmallBoard(apiBase: string, token: string): Promise<ImportedBoard> {
  const response = await fetch(`${apiBase}/api/v1/import?title=${encodeURIComponent("RAM board")}`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, "content-type": "text/html" },
    body: stickyClipboard(),
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`velmd import: HTTP ${response.status} ${text.slice(0, 300)}`);
  const parsed: ImportedBoard = JSON.parse(text);
  return parsed;
}
