(() => {
  const point = __POINT__;
  const isFrame = (element) => element?.tagName === "IFRAME" || element?.tagName === "FRAME";
  let hit = null;
  if (__HOVER__) {
    for (let scope = document; scope; ) {
      const hovered = scope.querySelectorAll(":hover");
      if (hovered.length === 0) break;
      hit = hovered[hovered.length - 1];
      scope = hit.shadowRoot;
    }
  }
  if (point && !isFrame(hit)) {
    hit = document.elementFromPoint(point.x, point.y);
    while (hit?.shadowRoot) {
      const inner = hit.shadowRoot.elementFromPoint(point.x, point.y);
      if (!inner || inner === hit) break;
      hit = inner;
    }
  }
  if (isFrame(hit)) {
    globalThis.__codebotClickFrame = hit;
    const box = hit.getBoundingClientRect();
    const style = getComputedStyle(hit);
    return {
      frameLeft: box.left + hit.clientLeft + (parseFloat(style.paddingLeft) || 0),
      frameTop: box.top + hit.clientTop + (parseFloat(style.paddingTop) || 0),
    };
  }
  if (!point || !hit) return null;
  let target = null;
  for (let node = hit; node && !target; node = node.getRootNode().host || null)
    target = node.closest("a[href],button,input,select,textarea,summary,label,[role],[contenteditable]");
  if (!target) return null;
  const tag = target.tagName.toLowerCase();
  const type = (target.getAttribute("type") || "").toLowerCase();
  if (tag === "input" && type === "password") return null;
  if (/password|one-time-code|cc-/.test(target.getAttribute("autocomplete") || "")) return null;
  const inputRoles = { checkbox: "checkbox", radio: "radio", button: "button", submit: "button", reset: "button", image: "button", range: "slider", search: "searchbox" };
  const tagRoles = { a: "link", button: "button", select: "combobox", textarea: "textbox", summary: "button", label: "label" };
  const textRoles = ["link", "button", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option", "checkbox", "radio", "switch", "treeitem", "label"];
  const role = target.getAttribute("role") || (tag === "input" ? inputRoles[type] || "textbox" : tagRoles[tag]) || tag;
  const text = (value) => (value || "").replace(/\s+/g, " ").trim();
  const tree = target.getRootNode();
  const byId = (id) => (typeof tree.getElementById === "function" ? tree : document).getElementById(id);
  const labelled = text((target.getAttribute("aria-labelledby") || "").split(/\s+/).map((id) => byId(id)?.textContent || "").join(" "));
  const editable = target.isContentEditable || tag === "textarea" || (tag === "input" && !["checkbox", "radio", "button", "submit", "reset", "image", "range"].includes(type)) || tag === "select";
  const fieldLabel = () => text([...(target.labels || [])].map((label) => label.textContent).join(" ")) || text(target.getAttribute("placeholder"));
  const valueNamed = tag === "input" && ["button", "submit", "reset"].includes(type);
  const name =
    text(target.getAttribute("aria-label")) ||
    labelled ||
    (editable || (tag === "input" && !valueNamed) ? fieldLabel() : "") ||
    (valueNamed ? text(target.value) : "") ||
    (!editable && textRoles.includes(role) ? text(target.innerText) : "") ||
    text(target.getAttribute("title")) ||
    text(target.getAttribute("alt"));
  return { role, name: name.slice(0, 160) };
})()
