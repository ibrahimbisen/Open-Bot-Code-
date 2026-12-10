import {
  isVelmBoardSummaries,
  isVelmConnectInfo,
  isVelmFileSaved,
  isVelmFlushAccepted,
  isVelmFlushRequest,
  isVelmOpenedBoard,
  isVelmPendingOpen,
  isVelmPendingOpenOrNull,
  isVelmStatus,
} from "@codebot/contracts/ipc";
import { guardedDecoder } from "@codebot/contracts/ipc-decoding";

export const decodeVelmStatus = guardedDecoder(isVelmStatus, "Velm status");
export const decodeVelmConnectInfo = guardedDecoder(isVelmConnectInfo, "Velm connection");
export const decodeVelmBoardSummaries = guardedDecoder(isVelmBoardSummaries, "Velm board list");
export const decodeVelmOpenedBoard = guardedDecoder(isVelmOpenedBoard, "Velm board");
export const decodeVelmPendingOpen = guardedDecoder(isVelmPendingOpen, "Velm open request");
export const decodeVelmPendingOpenOrNull = guardedDecoder(isVelmPendingOpenOrNull, "Velm open request");
export const decodeVelmFlushRequest = guardedDecoder(isVelmFlushRequest, "Velm flush request");
export const decodeVelmFlushAccepted = guardedDecoder(isVelmFlushAccepted, "Velm flush answer");
export const decodeVelmFileSaved = guardedDecoder(isVelmFileSaved, "Velm save answer");
