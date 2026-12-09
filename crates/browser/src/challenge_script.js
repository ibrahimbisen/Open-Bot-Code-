(() => {
  const body = document.body;
  const title = (document.title || "").trim();
  const raw = body ? body.textContent || "" : "";
  const text = raw.length < 8000 && body ? (body.innerText || "").replace(/\s+/g, " ").trim() : "";
  const short = raw.length < 8000 && text.length < 1500;
  const has = (selector) => document.querySelector(selector) !== null;
  const visible = (element) => {
    const rect = element.getBoundingClientRect();
    return rect.width > 20 && rect.height > 20;
  };
  const frame = (pattern) =>
    [...document.querySelectorAll("iframe")].some((element) => {
      const source = element.src || "";
      return pattern.test(source) && !/size=invisible/.test(source) && visible(element);
    });
  const filled = (selector) => [...document.querySelectorAll(selector)].some((element) => (element.value || "").length > 0);
  const turnstilePassed = filled("input[name='cf-turnstile-response']");
  const recaptchaPassed = filled("textarea[name='g-recaptcha-response']");
  const hcaptchaPassed = filled("textarea[name='h-captcha-response']");
  const puzzle = [...document.querySelectorAll("iframe")].some((element) => {
    if (!/\/recaptcha\/(api2|enterprise)\/bframe|hcaptcha\.com.*frame=challenge/.test(element.src || "")) return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 100 && rect.height > 100 && getComputedStyle(element).visibility !== "hidden";
  });
  const checkbox = (() => {
    if (puzzle) return null;
    const widgets = [...document.querySelectorAll("iframe")].filter((element) => {
      const source = element.src || "";
      return (
        (!turnstilePassed && /challenges\.cloudflare\.com/.test(source)) ||
        (!recaptchaPassed && /\/recaptcha\/(api2|enterprise)\/anchor/.test(source) && !/size=invisible/.test(source)) ||
        (!hcaptchaPassed && /hcaptcha\.com.*frame=checkbox/.test(source))
      );
    });
    for (const widget of widgets) {
      const rect = widget.getBoundingClientRect();
      if (rect.width < 200 || rect.width > 420 || rect.height < 50 || rect.height > 100) continue;
      if (rect.left < 0 || rect.top < 0 || rect.right > innerWidth || rect.bottom > innerHeight) continue;
      return { x: Math.round(rect.left + 28), y: Math.round(rect.top + rect.height / 2) };
    }
    return null;
  })();
  const turnstileField = !turnstilePassed && checkbox === null && has("input[name='cf-turnstile-response']");
  const viewport = { width: innerWidth, height: innerHeight };
  const found = (vendor, kind, signal) =>
    kind === "block"
      ? { vendor, kind, signal, checkbox: null, puzzle, turnstileField: false, viewport }
      : { vendor, kind, signal, checkbox, puzzle, turnstileField, viewport };

  if ((has("#cf-error-details") || has(".cf-error-code")) && /blocked|error 10(0[0-9]|20)|access denied/i.test(text))
    return found("cloudflare", "block", "cloudflare-error-page");
  const cloudflare = frame(/challenges\.cloudflare\.com/) || has("script[src*='/cdn-cgi/challenge-platform/']");
  if ((cloudflare || short) && has("#challenge-form, #challenge-running, #challenge-stage, #cf-challenge-running, .cf-browser-verification, #cf-please-wait"))
    return found("cloudflare", "non-interactive", "cloudflare-challenge-markup");
  const challengePage = has("script[src*='/cdn-cgi/challenge-platform/'][src*='/orchestrate/chl_page/']");
  if ((/^(just a moment|attention required)/i.test(title) && (short || challengePage)) || (/^one more step/i.test(title) && cloudflare))
    return found("cloudflare", "non-interactive", "cloudflare-title");
  if (frame(/captcha-delivery\.com/)) return found("datadome", "interactive", "datadome-frame");
  if (has("#px-captcha")) return found("perimeterx", "interactive", "px-captcha");
  if (/incapsula incident id/i.test(text)) return found("imperva", "block", "incapsula-incident");
  if (short && frame(/_Incapsula_Resource/)) return found("imperva", "interactive", "incapsula-frame");
  if (/^access denied/i.test(title) && /reference #\s*\d+\.[0-9a-f]+/i.test(text))
    return found("akamai", "block", "akamai-reference");
  if (short && has("#sec-if-cpt-container, #sec-cpt-if, #sec-container"))
    return found("akamai", "non-interactive", "akamai-sec-cpt");
  if (has("html:has(head > script[src*='.awswaf.com/'][src$='/captcha.js']) > body > #captcha-container"))
    return found("aws-waf", "interactive", "aws-waf-captcha");
  if (has("html:has(head > script[src*='.awswaf.com/'][src$='/challenge.js']) > body > #challenge-container"))
    return found("aws-waf", "non-interactive", "aws-waf-challenge");
  if (!short) return null;
  if (!turnstilePassed && frame(/challenges\.cloudflare\.com/)) return found("turnstile", "interactive", "turnstile-frame");
  if (turnstileField) return found("turnstile", "interactive", "turnstile-field");
  if (!hcaptchaPassed && frame(/hcaptcha\.com/)) return found("hcaptcha", "interactive", "hcaptcha-frame");
  if (!recaptchaPassed && frame(/\/recaptcha\/(api2|enterprise)\/|recaptcha\.net/))
    return found("recaptcha", "interactive", "recaptcha-frame");
  if (/you have been blocked|your request (has been|was) blocked|request blocked/i.test(text) || /^(access denied|403 forbidden)/i.test(title))
    return found("generic", "block", "block-text");
  if (/checking (if the site connection is secure|your browser)|verifying you are human|please wait while we (verify|check)/i.test(text))
    return found("generic", "non-interactive", "wait-text");
  if (turnstilePassed || recaptchaPassed || hcaptchaPassed) return null;
  if (/verify (that )?you are (a )?human|are you a robot|press (and|&) hold|complete the security check|unusual traffic from your (computer|network)/i.test(text))
    return found("generic", "interactive", "captcha-text");
  return null;
})()