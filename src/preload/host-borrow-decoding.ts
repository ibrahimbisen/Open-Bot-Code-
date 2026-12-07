import { decodeHostBorrowOverview, decodeHostBorrowStatus, decodeHostBorrowStopResult } from "@codebot/contracts/ipc";

export const decodeHostBorrowStatusFromMain = decodeHostBorrowStatus;
export const decodeHostBorrowOverviewFromMain = decodeHostBorrowOverview;
export const decodeHostBorrowStopResultFromMain = decodeHostBorrowStopResult;
