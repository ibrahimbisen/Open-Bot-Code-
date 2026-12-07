import { decodeLeftoverOverview, type LeftoverOverview } from "@codebot/contracts/ipc";

export function decodeLeftover(value: unknown): LeftoverOverview {
  return decodeLeftoverOverview(value);
}
