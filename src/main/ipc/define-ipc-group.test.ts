// @vitest-environment node

import {
  DEFAULT_SPEECH_SETTINGS,
  type DraftAttachment,
  type SpeechModelStatus,
  type VoiceModelStatus,
  type VoiceSettings,
  type VoiceTranscriptionInput,
  type VoiceTranscriptionResult,
} from "@codebot/contracts/ipc";
import type { IpcMainInvokeEvent } from "electron";
import { describe, expect, it, vi } from "vitest";
import { agentRequest } from "./agent-inputs";
import {
  authorizedHandler,
  eventHandler,
  eventPayloadHandler,
  handler,
  handlerGuards,
  payloadHandler,
  registerIpcGroup,
  routedHandler,
} from "./define-ipc-group";
import {
  parseSpeechApiKey,
  parseSpeechInput,
  parseSpeechSettings,
  parseVoiceApiKey,
  parseVoiceLiveStart,
  parseVoiceLiveStop,
  parseVoiceModelRequest,
  parseVoiceServerConnection,
  parseVoiceServerSave,
  parseVoiceSettings,
  parseVoiceStream,
  parseVoiceStreamAudio,
} from "./voice-inputs";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, ...arguments_: unknown[]) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, ...arguments_: unknown[]) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

const TRUSTED_EVENT = { senderFrame: { url: "codebot-app://app/index.html" } };
const UNTRUSTED_EVENT = { senderFrame: { url: "https://evil.example/index.html" } };

const READY: VoiceModelStatus = { modelId: "parakeet-tdt-0.6b-v3", phase: "ready", progress: null, message: null };

const SPEECH_READY: SpeechModelStatus = { modelId: "supertonic-3", phase: "ready", progress: null, message: null };

const RECORDING: DraftAttachment = {
  id: "recording-1",
  name: "voice.webm",
  size: 44,
  kind: "file",
  mimeType: "audio/webm",
  previewKind: "none",
  previewUrl: null,
};

const SETTINGS: VoiceSettings = { modelId: "parakeet-tdt-0.6b-v3", language: "automatic" };

function decodeNote(value: unknown): VoiceTranscriptionInput {
  return { audio: new TextEncoder().encode(String(value)) };
}

function registerVoice(
  transcribe: (input: VoiceTranscriptionInput, event?: IpcMainInvokeEvent) => VoiceTranscriptionResult,
  withEvent = false,
): void {
  registerIpcGroup("voice", {
    getModelStatus: handler(() => READY),
    getModelStatuses: handler(() => [READY]),
    prepareModel: handler(() => READY),
    downloadModel: payloadHandler(parseVoiceModelRequest, () => READY),
    cancelModelDownload: payloadHandler(parseVoiceModelRequest, () => READY),
    removeModel: payloadHandler(parseVoiceModelRequest, () => READY),
    getSettings: handler(() => ({ ...SETTINGS, saved: true })),
    setSettings: payloadHandler(parseVoiceSettings, (settings) => settings),
    transcribe: withEvent
      ? eventPayloadHandler(decodeNote, (event, input) => transcribe(input, event))
      : payloadHandler(decodeNote, (input) => transcribe(input)),
    setApiKey: payloadHandler(parseVoiceApiKey, () => READY),
    startStream: handler(() => ({ streamId: "stream-1" })),
    appendStream: payloadHandler(parseVoiceStreamAudio, () => undefined),
    finishStream: payloadHandler(parseVoiceStream, () => ({ text: "" })),
    cancelStream: payloadHandler(parseVoiceStream, () => undefined),
    getSpeechSettings: handler(() => DEFAULT_SPEECH_SETTINGS),
    setSpeechSettings: payloadHandler(parseSpeechSettings, (settings) => settings),
    getSpeechModelStatus: handler(() => SPEECH_READY),
    setSpeechApiKey: payloadHandler(parseSpeechApiKey, () => SPEECH_READY),
    downloadSpeechModel: handler(() => SPEECH_READY),
    cancelSpeechModelDownload: handler(() => SPEECH_READY),
    removeSpeechModel: handler(() => SPEECH_READY),
    speak: payloadHandler(parseSpeechInput, () => ({ pcm: new Uint8Array(2), sampleRate: 44_100 })),
    warmSpeech: handler(() => undefined),
    keepRecording: payloadHandler(decodeNote, () => RECORDING),
    getServer: handler(() => null),
    probeServer: payloadHandler(parseVoiceServerConnection, () => ({ ok: false, field: "address", message: "" })),
    setServer: payloadHandler(parseVoiceServerSave, () => null),
    startLive: payloadHandler(agentRequest(parseVoiceLiveStart), () => ({ sessionId: "live-1", sdp: "answer" })),
    stopLive: payloadHandler(parseVoiceLiveStop, () => undefined),
  });
}

describe("IPC group registration", () => {
  it("registers each request endpoint on the channel it declares, and no event", () => {
    registerVoice((input) => ({ text: `heard ${new TextDecoder().decode(input.audio)}` }));

    expect(registrations.get("voice:get-model-status")?.(TRUSTED_EVENT)).toBe(READY);
    expect(registrations.get("voice:transcribe")?.(TRUSTED_EVENT, "a note")).toEqual({ text: "heard a note" });
    expect(registrations.has("voice:model-status")).toBe(false);
  });

  it("keeps a bound handler behind the sender check", () => {
    let handled = 0;
    registerVoice(() => {
      handled += 1;
      return { text: "" };
    });

    expect(() => registrations.get("voice:transcribe")?.(UNTRUSTED_EVENT, "a note")).toThrow(
      "Rejected IPC request from an untrusted renderer.",
    );
    expect(handled).toBe(0);
  });

  it("keeps an event-and-payload handler behind the sender check, and gives it the sender's event", () => {
    const events: unknown[] = [];
    registerVoice((_input, event) => {
      events.push(event);
      return { text: "" };
    }, true);

    expect(() => registrations.get("voice:transcribe")?.(UNTRUSTED_EVENT, "a note")).toThrow(
      "Rejected IPC request from an untrusted renderer.",
    );
    expect(events).toEqual([]);
    registrations.get("voice:transcribe")?.(TRUSTED_EVENT, "a note");
    expect(events).toEqual([TRUSTED_EVENT]);
  });
});

describe("routedHandler", () => {
  const route = (answer: (fallback: () => unknown) => unknown) =>
    vi.fn((_event: IpcMainInvokeEvent, _payload: unknown, fallback: () => unknown) => answer(fallback));

  function bind(bound: ((channel: string) => void) | undefined, channel: string) {
    if (!bound) throw new Error("not routed");
    bound(channel);
    const listener = registrations.get(channel);
    if (!listener) throw new Error(`no listener on ${channel}`);
    return listener;
  }

  it("gives trusted calls to the route, once, and never an untrusted one", () => {
    const work = vi.fn((payload: string) => `ts ${payload}`);
    const routing = route(() => "routed");
    const listener = bind(
      routedHandler(
        payloadHandler((value) => String(value), work),
        routing,
      ),
      "test:routed-trusted",
    );
    expect(() => listener(UNTRUSTED_EVENT, "x")).toThrow("Rejected IPC request from an untrusted renderer.");
    expect(routing).not.toHaveBeenCalled();
    expect(listener(TRUSTED_EVENT, "x")).toBe("routed");
    expect(routing).toHaveBeenCalledWith(TRUSTED_EVENT, "x", expect.any(Function));
    expect(work).not.toHaveBeenCalled();
  });

  it("falls back to the original handler, with its own sender check and decoder", () => {
    const authorize = vi.fn((event: IpcMainInvokeEvent) => {
      if (event.sender?.id !== 1) throw new Error("not the main window");
    });
    const decode = vi.fn((value: unknown) => {
      if (typeof value !== "number") throw new Error("payload is invalid");
      return value;
    });
    const original = authorizedHandler(authorize, decode, (_event, payload) => payload * 2);
    const listener = bind(
      routedHandler(
        original,
        route((fallback) => fallback()),
      ),
      "test:routed-fallback",
    );
    expect(listener({ ...TRUSTED_EVENT, sender: { id: 1 } }, 21)).toBe(42);
    expect(() => listener({ ...TRUSTED_EVENT, sender: { id: 2 } }, 21)).toThrow("not the main window");
    expect(() => listener({ ...TRUSTED_EVENT, sender: { id: 1 } }, "21")).toThrow("payload is invalid");
    expect(handlerGuards(original)?.authorize).toBe(authorize);
  });

  it("describes every kind of handler of this module, and nothing else", () => {
    const answers = [
      bind(
        routedHandler(
          handler(() => "plain"),
          route((fallback) => fallback()),
        ),
        "test:routed-plain",
      ),
      bind(
        routedHandler(
          eventHandler((event) => event === TRUSTED_EVENT),
          route((fallback) => fallback()),
        ),
        "test:routed-event",
      ),
      bind(
        routedHandler(
          eventPayloadHandler(
            (value) => String(value),
            (_event, payload) => `${payload}!`,
          ),
          route((fallback) => fallback()),
        ),
        "test:routed-event-payload",
      ),
    ].map((listener) => listener(TRUSTED_EVENT, "p"));
    expect(answers).toEqual(["plain", true, "p!"]);
    expect(
      routedHandler(
        (channel: string) => channel,
        route(() => null),
      ),
    ).toBeUndefined();
    expect(
      routedHandler(
        "not a handler",
        route(() => null),
      ),
    ).toBeUndefined();
  });
});
