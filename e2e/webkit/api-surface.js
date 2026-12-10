void (async () => {
  const names = (target) => {
    const found = new Set();
    let current = target;
    let depth = 0;
    while (current && depth < 4) {
      for (const name of Object.getOwnPropertyNames(current)) found.add(name);
      for (const symbol of Object.getOwnPropertySymbols(current)) found.add(String(symbol));
      current = Object.getPrototypeOf(current);
      depth += 1;
      if (current === Object.prototype || current === Function.prototype) break;
    }
    return [...found].sort();
  };
  const read = (path) => {
    try {
      return path.split(".").reduce((value, key) => value?.[key], globalThis);
    } catch {
      return undefined;
    }
  };
  const surfaces = {};
  surfaces.window = Object.getOwnPropertyNames(window).sort();
  const constructors = surfaces.window.filter((name) => /^[A-Z]/u.test(name) && typeof window[name] === "function");
  for (const name of constructors) {
    const value = window[name];
    if (value?.prototype) surfaces[`${name}.prototype`] = names(value.prototype);
    surfaces[name] = Object.getOwnPropertyNames(value).sort();
  }
  for (const path of [
    "navigator",
    "document",
    "CSS",
    "Intl",
    "Math",
    "JSON",
    "Reflect",
    "Atomics",
    "WebAssembly",
    "console",
    "performance",
    "crypto",
    "crypto.subtle",
    "screen",
    "location",
    "history",
    "visualViewport",
    "Iterator.prototype",
    "AsyncIterator.prototype",
    "scheduler",
    "navigation",
  ]) {
    const value = read(path);
    if (value !== undefined && value !== null) surfaces[path] = names(value);
  }
  const intl = {};
  for (const key of [
    "DateTimeFormat",
    "NumberFormat",
    "Collator",
    "PluralRules",
    "RelativeTimeFormat",
    "ListFormat",
    "DisplayNames",
    "Segmenter",
    "Locale",
    "DurationFormat",
  ]) {
    intl[key] = typeof Intl[key] === "function";
  }
  const timeZones = typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : [];
  const dateSamples = {};
  const sampleDate = new Date(Date.UTC(2026, 11, 9, 15, 4, 5));
  const formats = {
    default: [undefined, {}],
    enUSDateTime: ["en-US", { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" }],
    enUSHour12: ["en-US", { hour: "numeric", minute: "2-digit", timeZone: "UTC" }],
    enUSh23: ["en-US-u-hc-h23", { hour: "numeric", minute: "2-digit", timeZone: "UTC" }],
    enGB: ["en-GB", { dateStyle: "full", timeStyle: "long", timeZone: "Europe/London" }],
    weekdayShort: ["en", { weekday: "short", month: "short", day: "numeric", timeZone: "UTC" }],
    relative: null,
  };
  for (const [key, spec] of Object.entries(formats)) {
    if (!spec) continue;
    try {
      dateSamples[key] = new Intl.DateTimeFormat(spec[0], { ...spec[1], timeZone: spec[1].timeZone ?? "UTC" }).format(
        sampleDate,
      );
    } catch (error) {
      dateSamples[key] = `error ${error}`;
    }
  }
  try {
    const relative = new Intl.RelativeTimeFormat("en", { numeric: "auto", style: "short" });
    dateSamples.relative = [-1, -3, 2]
      .map((n) => relative.format(n, "day"))
      .concat([relative.format(-5, "minute"), relative.format(-2, "month")]);
  } catch (error) {
    dateSamples.relative = `error ${error}`;
  }
  try {
    dateSamples.compact = [1234, 15300, 2_500_000].map((n) =>
      new Intl.NumberFormat("en", { notation: "compact" }).format(n),
    );
    dateSamples.currency = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(1234.5);
    dateSamples.percent = new Intl.NumberFormat("en", { style: "percent", maximumFractionDigits: 1 }).format(0.1234);
    dateSamples.unit = new Intl.NumberFormat("en", { style: "unit", unit: "megabyte", unitDisplay: "short" }).format(
      12.5,
    );
    dateSamples.list = new Intl.ListFormat("en", { style: "long", type: "conjunction" }).format(["a", "b", "c"]);
    dateSamples.region = new Intl.DisplayNames(["en"], { type: "region" }).of("TR");
    dateSamples.language = new Intl.DisplayNames(["en"], { type: "language" }).of("pt-BR");
    dateSamples.resolved = Intl.DateTimeFormat().resolvedOptions();
    dateSamples.segments = [...new Intl.Segmenter("en", { granularity: "sentence" }).segment("One. Two? Three!")].map(
      (part) => part.segment,
    );
    dateSamples.durationFormat =
      typeof Intl.DurationFormat === "function"
        ? new Intl.DurationFormat("en", { style: "short" }).format({ hours: 1, minutes: 2 })
        : "missing";
    dateSamples.localeMaximize = new Intl.Locale("jv").maximize().toString();
    dateSamples.hourCycleLocale = new Intl.Locale("en-US", { hourCycle: "h23" }).toString();
    dateSamples.toLocaleString = sampleDate.toLocaleString();
    dateSamples.toLocaleDateString = sampleDate.toLocaleDateString();
    dateSamples.toLocaleTimeString = sampleDate.toLocaleTimeString();
    dateSamples.numberToLocale = (1234567.891).toLocaleString();
  } catch (error) {
    dateSamples.error = String(error);
  }
  const media = {};
  for (const type of [
    "audio/webm;codecs=opus",
    "audio/webm",
    "audio/mp4",
    "audio/mp4;codecs=mp4a.40.2",
    "audio/ogg;codecs=opus",
    "video/webm;codecs=vp8",
    "video/webm;codecs=vp9",
    "video/mp4",
  ]) {
    media[`MediaRecorder:${type}`] = typeof MediaRecorder === "function" ? MediaRecorder.isTypeSupported(type) : false;
  }
  const audio = document.createElement("audio");
  for (const type of [
    "audio/webm;codecs=opus",
    "audio/ogg;codecs=opus",
    "audio/mpeg",
    "audio/wav",
    "audio/mp4",
    "audio/flac",
  ]) {
    media[`canPlay:${type}`] = audio.canPlayType(type);
  }
  const video = document.createElement("video");
  for (const type of ["video/webm;codecs=vp9", "video/mp4;codecs=avc1.42E01E", "video/mp4;codecs=hvc1"]) {
    media[`canPlay:${type}`] = video.canPlayType(type);
  }
  const features = {
    requestIdleCallback: typeof requestIdleCallback,
    structuredClone: typeof structuredClone,
    readableStreamAsyncIterator: typeof ReadableStream?.prototype?.[Symbol.asyncIterator],
    readableStreamFrom: typeof ReadableStream?.from,
    errorCaptureStackTrace: typeof Error.captureStackTrace,
    errorStackTraceLimit: typeof Error.stackTraceLimit,
    iteratorHelpers: typeof Iterator?.prototype?.map,
    promiseTry: typeof Promise.try,
    regexpEscape: typeof RegExp.escape,
    fromBase64: typeof Uint8Array.fromBase64,
    arrayFromAsync: typeof Array.fromAsync,
    setUnion: typeof Set.prototype.union,
    objectGroupBy: typeof Object.groupBy,
    withResolvers: typeof Promise.withResolvers,
    clipboardRead: typeof navigator.clipboard?.read,
    clipboardReadText: typeof navigator.clipboard?.readText,
    caretPositionFromPoint: typeof document.caretPositionFromPoint,
    caretRangeFromPoint: typeof document.caretRangeFromPoint,
    scrollIntoViewIfNeeded: typeof Element.prototype.scrollIntoViewIfNeeded,
    checkVisibility: typeof Element.prototype.checkVisibility,
    moveBefore: typeof Element.prototype.moveBefore,
    showPopover: typeof HTMLElement.prototype.showPopover,
    startViewTransition: typeof document.startViewTransition,
    dialogRequestClose: typeof HTMLDialogElement.prototype.requestClose,
    closeWatcher: typeof globalThis.CloseWatcher,
    navigationApi: typeof globalThis.navigation,
    urlPattern: typeof globalThis.URLPattern,
    eyeDropper: typeof globalThis.EyeDropper,
    keyboardLayout: typeof navigator.keyboard?.getLayoutMap,
    userAgentData: typeof navigator.userAgentData,
    speechRecognition: typeof globalThis.SpeechRecognition,
    webkitSpeechRecognition: typeof globalThis.webkitSpeechRecognition,
    speechSynthesis: typeof globalThis.speechSynthesis,
    getDisplayMedia: typeof navigator.mediaDevices?.getDisplayMedia,
    getUserMedia: typeof navigator.mediaDevices?.getUserMedia,
    mediaStreamTrackProcessor: typeof globalThis.MediaStreamTrackProcessor,
    imageDecoder: typeof globalThis.ImageDecoder,
    videoDecoder: typeof globalThis.VideoDecoder,
    audioDecoder: typeof globalThis.AudioDecoder,
    offscreenCanvas: typeof globalThis.OffscreenCanvas,
    compressionStream: typeof globalThis.CompressionStream,
    webgpu: typeof navigator.gpu,
    webgl2: Boolean(document.createElement("canvas").getContext("webgl2")),
    sharedArrayBuffer: typeof globalThis.SharedArrayBuffer,
    crossOriginIsolated: globalThis.crossOriginIsolated,
    showOpenFilePicker: typeof globalThis.showOpenFilePicker,
    fileSystemAccessHandle: typeof DataTransferItem.prototype.getAsFileSystemHandle,
    webkitGetAsEntry: typeof DataTransferItem.prototype.webkitGetAsEntry,
    fontsCheck: typeof document.fonts?.check,
    highlights: typeof CSS.highlights,
    registerProperty: typeof CSS.registerProperty,
    focusVisibleOption: (() => {
      let read = false;
      const probe = document.createElement("button");
      document.body.append(probe);
      probe.focus({
        get focusVisible() {
          read = true;
          return false;
        },
      });
      probe.remove();
      return read;
    })(),
    inert: "inert" in HTMLElement.prototype,
    popoverHint: (() => {
      const probe = document.createElement("div");
      probe.setAttribute("popover", "hint");
      return probe.popover;
    })(),
    temporal: typeof globalThis.Temporal,
  };
  const result = {
    host: window.__runner.host,
    ua: navigator.userAgent,
    surfaces,
    intl,
    timeZones,
    dateSamples,
    media,
    features,
  };
  await window.__runner.call({ cmd: "write", name: "api-surface.json", text: JSON.stringify(result) });
  await window.__runner.call({ cmd: "done", code: 0 });
})();
