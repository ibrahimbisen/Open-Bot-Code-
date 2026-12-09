(() => {
  if (globalThis.__codebotConsent) return;
  globalThis.__codebotConsent = true;
  const selectors = ["#onetrust-reject-all-handler","#CybotCookiebotDialogBodyButtonDecline","#didomi-notice-disagree-button",".cky-btn-reject",".cmplz-btn.cmplz-deny",".osano-cm-denyAll",".iubenda-cs-reject-btn","[data-testid='uc-deny-all-button']"];
  const rejectLabel = new RegExp("^(?:(?:reject|decline|deny|refuse|disagree)(?: all)?(?: (?:optional |non essential |additional )?cookies)?|(?:i )?do not (?:accept|agree)|(?:use |allow |accept )?(?:strictly )?(?:necessary|essential|required) (?:cookies )?only|(?:use |allow |accept )?only (?:strictly )?(?:necessary|essential|required)(?: cookies)?|continue without (?:accepting|agreeing|consent)|(?:alle )?(?:cookies )?ablehnen|nur (?:notwendige|essenzielle|erforderliche)(?: cookies)?(?: (?:akzeptieren|zulassen|erlauben|verwenden))?|(?:tout )?refuser(?: tout)?|continuer sans accepter|rechazar(?: todo| todas)?(?: las cookies)?|rifiuta(?: tutto| tutti)?|odrzuć(?: wszystkie)?|(?:alles )?weigeren|rejeitar(?: tudo| todos)?)$", "u");
  const cookieText = new RegExp("cookie|ciasteczk", "iu");
  const consentName = new RegExp("cookie|consent|gdpr|cmp", "iu");
  const candidates = "button, [role=button], input[type=button], input[type=submit], a";
  let done = false;
  let timer = 0;
  const watched = new WeakSet();

  const roots = () => {
    const found = [document];
    for (let index = 0; index < found.length && index < 50; index++) {
      for (const element of found[index].querySelectorAll("*")) if (element.shadowRoot) found.push(element.shadowRoot);
    }
    return found;
  };
  const visible = (element) => {
    if (element.getClientRects().length === 0 || element.disabled) return false;
    const style = getComputedStyle(element);
    return style.visibility !== "hidden" && style.display !== "none";
  };
  const label = (element) =>
    (element.getAttribute("aria-label") || element.innerText || element.value || "")
      .toLowerCase()
      .replace(/[^\p{L}\p{N}]+/gu, " ")
      .trim();
  const safeLink = (element) => {
    if (element.tagName !== "A") return true;
    const href = element.getAttribute("href");
    return !href || href.startsWith("#") || href.startsWith("javascript:");
  };
  const deepText = (node, depth) => {
    let content = node.nodeType === Node.ELEMENT_NODE ? node.innerText || "" : "";
    if (node.nodeType !== Node.ELEMENT_NODE)
      for (const child of node.children) if (child.tagName !== "STYLE" && child.tagName !== "SCRIPT") content += " " + (child.innerText || "");
    if (depth >= 5) return content;
    if (node.shadowRoot) content += " " + deepText(node.shadowRoot, depth + 1);
    for (const element of node.querySelectorAll("*")) {
      if (content.length >= 5000) break;
      if (element.shadowRoot) content += " " + deepText(element.shadowRoot, depth + 1);
    }
    return content;
  };
  const inBanner = (element) => {
    let text = false;
    let container = false;
    let node = element;
    for (let depth = 0; node && node !== document.body && node !== document.documentElement && depth < 15; depth++) {
      if (node.nodeType === Node.ELEMENT_NODE) {
        const content = text ? "" : deepText(node, 0);
        if (!text && content.length < 5000 && cookieText.test(content)) text = true;
        const role = node.getAttribute("role");
        const position = getComputedStyle(node).position;
        if (
          node.tagName === "DIALOG" ||
          role === "dialog" ||
          role === "alertdialog" ||
          node.getAttribute("aria-modal") === "true" ||
          position === "fixed" ||
          position === "sticky" ||
          consentName.test(node.id) ||
          consentName.test(node.getAttribute("class") || "")
        )
          container = true;
        if (text && container) return true;
      }
      node = node.parentElement || node.getRootNode().host;
    }
    return false;
  };
  const find = (all) => {
    for (const root of all) {
      for (const selector of selectors) {
        const element = root.querySelector(selector);
        if (element && visible(element)) return element;
      }
    }
    for (const root of all) {
      for (const element of root.querySelectorAll(candidates)) {
        const text = label(element);
        if (text.length > 0 && text.length <= 60 && rejectLabel.test(text) && safeLink(element) && visible(element) && inBanner(element))
          return element;
      }
    }
    return null;
  };
  const observer = new MutationObserver(() => {
    if (!done && !timer) timer = setTimeout(scan, 250);
  });
  const options = {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["class", "style", "hidden", "aria-hidden", "open"],
  };
  const watch = (all) => {
    for (const root of all) {
      if (watched.has(root)) continue;
      watched.add(root);
      observer.observe(root === document ? document.documentElement : root, options);
    }
  };
  const stop = () => {
    done = true;
    globalThis.__codebotConsent = "stopped";
    clearTimeout(timer);
    observer.disconnect();
  };
  globalThis.__codebotConsentStop = stop;
  function scan() {
    timer = 0;
    if (done) return;
    const all = roots();
    watch(all);
    const target = find(all);
    if (!target) return;
    stop();
    target.click();
  }
  setTimeout(stop, 15000);
  scan();
})();