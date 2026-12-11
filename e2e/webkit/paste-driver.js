// Paste check for the WKWebView runner: pastes a screenshot (PNG + TIFF), a PNG, a TIFF and a copied image file into
// the composer through the real clipboard and the page's real paste handling, and writes what WebKit gave the page
// (`result.json`). The runner saves the clipboard before the first paste and puts it back at the end.
//   wk-runner --root crates/tauri-shell/web/dist --page "index.html?mode=mock" --out DIR \
//     --init <file that sets window.__PASTE_IMAGE = "/abs/path/image.png"> \
//     --driver e2e/webkit/walk-lib.js --driver e2e/webkit/paste-driver.js
void (async () => {
  const w = window.__walk;
  const out = { events: [] };
  try {
    await w.waitFor(() => window.codebot && document.querySelector(".app-frame"), 30000, "app");
    await w.settle(1500);
    const editor = await w.waitFor(() => document.querySelector(".composer-editor-surface"), 15000, "composer");
    document.addEventListener(
      "paste",
      (e) => {
        const c = e.clipboardData;
        out.events.push({
          types: [...c.types],
          files: [...c.files].map((f) => [f.name, f.type, f.size]),
          items: [...c.items].map((i) => [i.kind, i.type]),
          prevented: e.defaultPrevented,
        });
      },
      true,
    );
    for (const kind of ["screenshot", "png", "tiff", "file"]) {
      editor.focus();
      const before = document.querySelectorAll("[class*=attachment]").length;
      const r = await window.__runner.call({ cmd: "paste", kind, path: window.__PASTE_IMAGE });
      await w.settle(1200);
      out[kind] = {
        reply: r,
        attachmentNodes: document.querySelectorAll("[class*=attachment]").length - before,
        text: editor.textContent.slice(0, 200),
        errors: window.__runnerErrors,
      };
      await window.__runner.call({ cmd: "snapshot", name: "after-" + kind });
    }
  } catch (e) {
    out.error = String((e && e.stack) || e);
  }
  await window.__runner.call({ cmd: "restorePasteboard" });
  await w.write("result.json", out);
  await w.done(0);
})();
