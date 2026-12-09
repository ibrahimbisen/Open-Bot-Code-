// Page functions of secure authentication (typed passwords and one-time codes). The Electron engine (browser-cdp.ts) and
// the hosted-page route (browser-rust-pages.ts) run the SAME text, so a page cannot tell the two apart and the rules stay
// in one place.
import { LOADED_FROM_NETWORK } from "./browser-card-fill";

/** Page expression of the fields that must not change between the target check and the write. */
export const SECRET_FINGERPRINT_FIELDS = `[this.localName, this.type, this.id, this.name, this.getAttribute('autocomplete'), this.getAttribute('aria-label'), this.form?.action, this.form?.method, [...(this.form?.elements ?? [])].some((element) => element.hasAttribute('formmethod') && element.getAttribute('formmethod').trim().toLowerCase() !== 'post')]`;
export const SECRET_FINGERPRINT_FUNCTION = `function() { return JSON.stringify(${SECRET_FINGERPRINT_FIELDS}); }`;

/** Origin of the page when the node is a live field of it (`input`: an enabled, editable password/text/tel/number input), else false. */
export const SECRET_TARGET_FUNCTION = `function(input) { return this.isConnected && this.ownerDocument === document && (location.protocol === 'https:' || location.protocol === 'http:') && (!input || (this.localName === 'input' && !this.disabled && !this.readOnly && ['password','text','tel','number'].includes(this.type))) ? location.origin : false; }`;

/** What the field is for: a password or a one-time code, a hidden password, loaded from the network. */
export const SECRET_KIND_FUNCTION = `function() {
              const words = (text) => text.replace(/([a-z])([A-Z0-9])/g, '$1 $2').toLowerCase().replace(/[^a-z0-9]+/g, ' ');
              const labelledBy = (this.getAttribute('aria-labelledby') ?? '').split(/\\s+/).map((id) => (id && this.getRootNode().getElementById?.(id)?.textContent) || '');
              const named = words([this.id, this.name, this.getAttribute('aria-label') ?? '', this.getAttribute('placeholder') ?? '', this.title, ...[...(this.labels ?? [])].map((label) => label.textContent ?? ''), ...labelledBy].join(' '));
              const codeWord = /totp|\\b(?:otp|2fa|mfa)+(?:code|token|pin)?\\b|\\bauthenticator\\b|\\bauthentication ?(?:app|code)\\b|\\bone ?time ?(?:code|password|passcode|pin)\\b|\\bverification ?code\\b|\\btwo ?(?:factor|step)\\b|\\bmulti ?factor\\b/;
              const authenticatorForm = () => { const text = words(this.form?.innerText ?? ''); return /\\bauthenticator\\b|\\bauthentication ?app\\b|\\btotp\\b/.test(text) && !/\\be ?mail(?:ed)?\\b|\\bsms\\b|\\btext (?:message|messaged)\\b|\\btexted\\b/.test(text); };
              const oneTimeCode = (this.getAttribute('autocomplete') ?? '').toLowerCase().split(/\\s+/).includes('one-time-code') || (['text', 'tel', 'number'].includes(this.type) && (codeWord.test(named) || (/\\b(?:pass)?code\\b/.test(named) && authenticatorForm())) && !/backup|recovery|mail|phone|sms|name|label|promo|coupon|voucher|discount|gift|invite|referral|zip|postal|country|card|cvc|cvv|csc/.test(named));
              const shown = (element) => element.checkVisibility({ visibilityProperty: true });
              const formInputs = [...(this.form?.elements ?? [])].filter((element) => element.localName === 'input' && element !== this);
              const hiddenPassword = this.type === 'password' && !shown(this) && formInputs.some((element) => ['text', 'email', 'tel'].includes(element.type) && !element.disabled && !element.readOnly && shown(element)) && !formInputs.some((element) => element.type === 'password' && shown(element));
              return { password: this.type === 'password' || (this.type === 'text' && !['', 'none'].includes(getComputedStyle(this).getPropertyValue('-webkit-text-security'))), oneTimeCode, hiddenPassword, network: ${LOADED_FROM_NETWORK} };
            }`;

/** Run on the visible text field: the one hidden, enabled password field of its form, or null. */
export const SECRET_HIDDEN_PASSWORD_FUNCTION = `function() {
            const shown = (element) => element.checkVisibility({ visibilityProperty: true });
            if (this.localName !== 'input' || this.type !== 'text' || !shown(this)) return null;
            const passwords = [...(this.form?.elements ?? [])].filter((element) => element.localName === 'input' && element.type === 'password');
            const [password] = passwords;
            return passwords.length === 1 && !shown(password) && !password.disabled && !password.readOnly ? password : null;
          }`;

export const SECRET_WRITE_HIDDEN_FUNCTION = `function(origin, text) {
                if (!this.isConnected || this.ownerDocument !== document || location.origin !== origin || this.disabled || this.readOnly || this.type !== 'password') throw new Error('Authentication target changed.');
                Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(this, text);
                this.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, inputType: 'insertText' }));
                if (this.value !== text) throw new Error('Authentication field did not keep the value.');
              }`;

export const SECRET_ENTER_VALID_FUNCTION = `function(origin, input) { return this.isConnected && this.ownerDocument === document && location.origin === origin && (!input || (!this.disabled && !this.readOnly)); }`;

export const SECRET_SELECT_FUNCTION = `function(origin) {
                if (!this.isConnected || this.ownerDocument !== document || location.origin !== origin || this.disabled || this.readOnly) throw new Error('Authentication target changed.');
                this.select();
              }`;

export const SECRET_BUTTON_READY_FUNCTION = `function(origin, expected) {
                return new Promise((resolve, reject) => {
                  const finish = (error) => { observer.disconnect(); clearTimeout(timer); error ? reject(new Error(error)) : resolve(); };
                  const check = () => {
                    if (!this.isConnected || this.ownerDocument !== document || location.origin !== origin || JSON.stringify(${SECRET_FINGERPRINT_FIELDS}) !== expected) return finish('Authentication target changed.');
                    if (!this.disabled && this.getAttribute('aria-disabled') !== 'true') finish();
                  };
                  const observer = new MutationObserver(check);
                  const timer = setTimeout(() => finish('Authentication submit button is not ready.'), 2000);
                  observer.observe(this, { attributes: true });
                  observer.observe(this.getRootNode(), { childList: true, subtree: true });
                  check();
                });
              }`;

export const SECRET_SCAN_FUNCTION = `function(secret) {
  const found = (value) => typeof value === 'string' && value.includes(secret);
  if (found(document.title) || found(location.href)) return true;
  const walk = (root) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    for (let node = walker.currentNode; node; node = walker.nextNode()) {
      if (node.nodeType === Node.TEXT_NODE) {
        if (found(node.data)) return true;
        continue;
      }
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      if ('value' in node && found(String(node.value))) return true;
      for (const attribute of node.attributes) if (found(attribute.value)) return true;
      if (node.shadowRoot && walk(node.shadowRoot)) return true;
    }
    return false;
  };
  return walk(document);
}`;
