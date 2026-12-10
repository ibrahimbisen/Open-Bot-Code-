import { type MockServer, sendJson, sendText, startMock } from "./http";

export const PAGE_TITLE = "Open Bot Code E2E page";
export const PAGE_MARKER = "e2e-marker-7f3a";
export const FETCH_MARKER = "e2e-fetch-91c2";
/** The title `/title-later.html` sets by script 1.5 s after it loaded (no navigation). */
export const LATER_TITLE = "Open Bot Code E2E title set later";

export interface WebMock extends MockServer {
  requests: string[];
  pageUrl: string;
  fetchUrl: string;
  /** A page whose script changes `document.title` after it loaded. */
  titleLaterUrl: string;
}

const PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>${PAGE_TITLE}</title></head>
<body>
<main>
<h1>E2E local page</h1>
<p id="marker">${PAGE_MARKER}</p>
<button type="button" onclick="document.getElementById('clicks').textContent = String(Number(document.getElementById('clicks').textContent) + 1)">Count</button>
<span id="clicks">0</span>
<label>Name <input name="name"></label>
</main>
</body>
</html>
`;

const TITLE_LATER = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Open Bot Code E2E title first</title></head>
<body>
<p>The title changes in 1.5 s.</p>
<script>setTimeout(() => { document.title = ${JSON.stringify(LATER_TITLE)}; }, 1500);</script>
</body>
</html>
`;

export async function startWebMock(): Promise<WebMock> {
  const requests: string[] = [];
  const server = await startMock((request, _body, response) => {
    const path = request.url ?? "/";
    requests.push(`${request.method ?? "GET"} ${path}`);
    if (path.startsWith("/page")) return sendText(response, 200, "text/html; charset=utf-8", PAGE);
    if (path.startsWith("/title-later")) return sendText(response, 200, "text/html; charset=utf-8", TITLE_LATER);
    if (path.startsWith("/fetch")) return sendText(response, 200, "text/plain; charset=utf-8", `${FETCH_MARKER}\n`);
    if (path.startsWith("/json")) return sendJson(response, 200, { marker: FETCH_MARKER });
    sendText(response, 404, "text/plain", "not found");
  });
  return {
    ...server,
    requests,
    pageUrl: `${server.origin}/page.html`,
    fetchUrl: `${server.origin}/fetch.txt`,
    titleLaterUrl: `${server.origin}/title-later.html`,
  };
}
