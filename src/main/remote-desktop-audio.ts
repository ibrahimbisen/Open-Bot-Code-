export const REMOTE_DESKTOP_AUDIO_MESSAGE_SOURCE = "codebot-remote-desktop";

export function remoteDesktopAudioScript(): string {
  return `{
const audioSessionId = /\\/sessions\\/([A-Za-z0-9-]+)\\/moonlight(?:\\/|$)/.exec(location.pathname)?.[1];
let audioMuted = false;
const applyAudio = () => {
  for (const element of document.querySelectorAll("audio")) element.volume = audioMuted ? 0 : 1;
};
const announceAudio = () => {
  window.parent.postMessage({ source: "codebot-moonlight", type: "viewer-audio", sessionId: audioSessionId, available: true }, "*");
};
addEventListener("message", (event) => {
  if (event.source !== window.parent) return;
  const data = event.data;
  if (!data || data.source !== ${JSON.stringify(REMOTE_DESKTOP_AUDIO_MESSAGE_SOURCE)} || data.type !== "audio" || typeof data.muted !== "boolean") return;
  audioMuted = data.muted;
  applyAudio();
});
document.addEventListener("play", applyAudio, true);
if (audioSessionId && window.RTCPeerConnection) {
  const AudioPeer = window.RTCPeerConnection;
  window.RTCPeerConnection = class extends AudioPeer {
    constructor(...args) {
      super(...args);
      this.addEventListener("track", (event) => {
        if (event.track.kind !== "audio") return;
        applyAudio();
        announceAudio();
      });
    }
  };
}
}
`;
}
