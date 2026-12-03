import { defineMessages } from "../../../message";

export const messages = defineMessages("error.advanced", {
  "error.advanced.unsupported": "This server does not support the advanced features switches. Update the server.",
  "error.advanced.invalidChange": "The advanced feature change is not valid.",
  "error.advanced.featureOff":
    "This tool is not available because the feature is off. The user can turn it on in Settings > Advanced features.",
  "error.advanced.browserUnsupported": "This server does not support the browser switch. Update the server.",
  "error.advanced.browserOff": "The browser is off. The user can turn it on in Settings > Advanced features.",
});
