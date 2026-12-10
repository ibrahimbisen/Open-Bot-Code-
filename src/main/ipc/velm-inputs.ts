import {
  isVelmBoardRef,
  isVelmFlushDoneInput,
  isVelmNewBoardInput,
  isVelmSaveFileInput,
  type VelmBoardRef,
  type VelmFlushDoneInput,
  type VelmNewBoardInput,
  type VelmSaveFileInput,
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

export function parseVelmSaveFile(input: unknown): VelmSaveFileInput {
  if (isVelmSaveFileInput(input)) return { name: input.name, mime: input.mime, bytes: input.bytes };
  throw new Error("Velm file to save is invalid.");
}
