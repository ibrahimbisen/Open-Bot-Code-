interface RendererSender {
  readonly sender: { readonly id: number };
  readonly senderFrame: object | null;
}

interface MainRendererWindow {
  isDestroyed(): boolean;
  readonly webContents: { readonly id: number; readonly mainFrame: object };
}

export function requireMainRenderer(getMainWindow: () => MainRendererWindow | null): (event: RendererSender) => void {
  return (event) => {
    const window = getMainWindow();
    if (
      !window ||
      window.isDestroyed() ||
      event.sender.id !== window.webContents.id ||
      event.senderFrame !== window.webContents.mainFrame
    ) {
      throw new Error("Rejected IPC request outside the main window.");
    }
  };
}
