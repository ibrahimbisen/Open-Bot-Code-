import { defineMessages } from "../../message";

export const messages = defineMessages("velm", {
  "velm.title": "Velm",
  "velm.frameTitle": "Velm boards",
  "velm.openBoardFailed": "Velm could not open the board.",
  "velm.newBoardFailed": "Velm could not make the board.",
  "velm.saveFailed": "The file could not be written.",
  "velm.saveUnreadable": "OpenBot Code could not read the file to save.",
  "velm.reload": "Reload Velm",
  "velm.starting": "Starting Velm",
  "velm.reconnecting": "Connecting again",
  "velm.down.title": "Velm stopped",
  "velm.down.description": "The Velm service on this computer stopped.",
  "velm.noWebGpu.title": "Velm needs WebGPU",
  "velm.noWebGpu.description":
    "This computer cannot draw boards with WebGPU. Update the operating system or the graphics driver and try again.",
  "velm.unavailable.title": "Velm is not available",
  "velm.unavailable.description": "This version of OpenBot Code cannot show Velm boards on this computer.",
  "velm.noAnswer.title": "Velm does not respond",
  "velm.noAnswer.description": "The board view did not start. Reload Velm to try again.",
  "velm.failed.title": "Velm stopped working",
  "velm.failed.unauthorized": "Velm did not accept the connection key. Reload Velm to connect again.",
  "velm.failed.apiUnreachable": "The board view cannot connect to the Velm service on this computer.",
  "velm.failed.initTimeout": "The board view did not get its connection details in time. Reload Velm to try again.",
  "velm.failed.internal": "The board view stopped because of an error.",
});
