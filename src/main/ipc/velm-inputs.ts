import {
  isVelmBoardRef,
  isVelmFlushDoneInput,
  isVelmNewBoardInput,
  type VelmBoardRef,
  type VelmFlushDoneInput,
  type VelmNewBoardInput,
} from "@codebot/contracts/ipc";

/** `velm:open-board`: only the id goes on to the core. */
export function parseVelmBoardRef(input: unknown): VelmBoardRef {
  if (isVelmBoardRef(input)) return { id: input.id };
  throw new Error("Velm board reference is invalid.");
}

/** `velm:new-board`: no input, or `{ title? }`. Only the title goes on to the core. */
export function parseVelmNewBoardInput(input: unknown): VelmNewBoardInput | undefined {
  if (input === undefined) return undefined;
  if (isVelmNewBoardInput(input)) return input.title === undefined ? {} : { title: input.title };
  throw new Error("Velm new board input is invalid.");
}

/** `velm:flush-done`: the id of the flush request and whether some edits did not reach velmd. */
export function parseVelmFlushDone(input: unknown): VelmFlushDoneInput {
  if (isVelmFlushDoneInput(input)) return { id: input.id, unsaved: input.unsaved };
  throw new Error("Velm flush answer is invalid.");
}
