import {
  isVelmBoardRef,
  isVelmFlushDoneInput,
  isVelmNewBoardInput,
  type VelmBoardRef,
  type VelmFlushDoneInput,
  type VelmNewBoardInput,
} from "@codebot/contracts/ipc";

export function parseVelmBoardRef(input: unknown): VelmBoardRef {
  if (isVelmBoardRef(input)) return { id: input.id };
  throw new Error("Velm board reference is invalid.");
}

export function parseVelmNewBoardInput(input: unknown): VelmNewBoardInput | undefined {
  if (input === undefined) return undefined;
  if (isVelmNewBoardInput(input)) return input.title === undefined ? {} : { title: input.title };
  throw new Error("Velm new board input is invalid.");
}

export function parseVelmFlushDone(input: unknown): VelmFlushDoneInput {
  if (isVelmFlushDoneInput(input)) return { id: input.id, unsaved: input.unsaved };
  throw new Error("Velm flush answer is invalid.");
}
