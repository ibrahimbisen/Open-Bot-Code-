import { decodeHostBorrowOverview, decodeHostBorrowStatus, decodeHostBorrowStopResult } from "@codebot/contracts/ipc";

export function decodeHostBorrowStatusFromMain(value: unknown) {
  return decodeHostBorrowStatus(value);
}

export function decodeHostBorrowOverviewFromMain(value: unknown) {
  return decodeHostBorrowOverview(value);
}

export function decodeHostBorrowStopResultFromMain(value: unknown) {
  return decodeHostBorrowStopResult(value);
}
