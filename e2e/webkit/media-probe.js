void (async () => {
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  async function decode(blob) {
    const context = new AudioContext();
    try {
      const decoded = await context.decodeAudioData(await blob.arrayBuffer());
      return { ok: true, seconds: Math.round(decoded.duration * 100) / 100, sampleRate: decoded.sampleRate };
    } catch (error) {
      return { ok: false, error: String(error) };
    } finally {
      await context.close();
    }
  }

  async function record(options, timeslice, seconds) {
    const context = new AudioContext();
    const oscillator = context.createOscillator();
    const destination = context.createMediaStreamDestination();
    oscillator.connect(destination);
    oscillator.start();
    const recorder = options ? new MediaRecorder(destination.stream, options) : new MediaRecorder(destination.stream);
    const chunks = [];
    const partials = [];
    recorder.addEventListener("dataavailable", (event) => {
      if (event.data.size === 0) return;
      chunks.push(event.data);
      if (recorder.state === "recording" && partials.length < 3) {
        partials.push(decode(new Blob(chunks, { type: recorder.mimeType })));
      }
    });
    const stopped = new Promise((resolve) => recorder.addEventListener("stop", resolve, { once: true }));
    recorder.start(timeslice);
    await sleep(seconds * 1000);
    recorder.stop();
    await stopped;
    oscillator.stop();
    await context.close();
    const blob = new Blob(chunks, { type: recorder.mimeType });
    return {
      requested: options?.mimeType ?? "(default)",
      mimeType: recorder.mimeType,
      chunks: chunks.length,
      bytes: blob.size,
      partial: await Promise.all(partials),
      final: await decode(blob),
    };
  }

  const result = { host: window.__runner.host, mediaRecorder: typeof MediaRecorder, cases: [] };
  const types = [
    "audio/webm;codecs=opus",
    "audio/mp4",
    "audio/mp4;codecs=mp4a.40.2",
    "audio/webm",
    "audio/ogg;codecs=opus",
  ];
  result.supported = Object.fromEntries(
    types.map((type) => [type, typeof MediaRecorder === "function" && MediaRecorder.isTypeSupported(type)]),
  );
  if (typeof MediaRecorder === "function") {
    for (const [options, timeslice] of [
      [undefined, 250],
      [{ mimeType: "audio/webm;codecs=opus", audioBitsPerSecond: 32000 }, 250],
    ]) {
      if (options && !MediaRecorder.isTypeSupported(options.mimeType)) continue;
      try {
        result.cases.push(await record(options, timeslice, 2));
      } catch (error) {
        result.cases.push({ requested: options?.mimeType ?? "(default)", error: String(error) });
      }
    }
  }
  await window.__runner.call({ cmd: "write", name: "media-probe.json", text: JSON.stringify(result, null, 2) });
  await window.__runner.call({ cmd: "done", code: 0 });
})();
