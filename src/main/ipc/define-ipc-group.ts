import {
  IPC_ENDPOINTS,
  type IpcEndpointGroup,
  type IpcEndpoints,
  type RequestEndpoint,
  type Untyped,
} from "@codebot/contracts/ipc";
import type { IpcMainInvokeEvent } from "electron";
import {
  type AuthorizeSender,
  handleTrusted,
  handleTrustedWithEvent,
  type PayloadDecoder,
  type TakesEventOnly,
  type TakesNoArguments,
} from "../trusted-ipc";

declare const boundPayload: unique symbol;
declare const boundResult: unique symbol;

export interface BoundHandler<in out Payload, out Result> {
  (channel: string): void;
  readonly [boundPayload]?: (payload: Payload) => Payload;
  readonly [boundResult]?: Result;
}

type UntypedHandler = (channel: string) => void;

/** The sender check and payload decoder of a handler. The Rust bridge repeats them before it routes a call to Rust. */
export interface HandlerGuards {
  readonly authorize?: AuthorizeSender;
  readonly decode?: PayloadDecoder<unknown>;
}

/** What a bound handler does with one call that passed the trusted-renderer check: its own checks, then its work. */
type HandlerCall = (event: IpcMainInvokeEvent, payload: unknown) => unknown;

const handlerGuardTable = new WeakMap<object, HandlerGuards>();
const handlerCallTable = new WeakMap<object, HandlerCall>();

export function handlerGuards(bound: unknown): HandlerGuards | undefined {
  return typeof bound === "function" ? handlerGuardTable.get(bound) : undefined;
}

function described<Bound extends UntypedHandler>(bound: Bound, call: HandlerCall, guards?: HandlerGuards): Bound {
  handlerCallTable.set(bound, call);
  if (guards) handlerGuardTable.set(bound, guards);
  return bound;
}

const passPayload: PayloadDecoder<unknown> = (value) => value;

/**
 * A handler that gives each call to `route` first: the calls that pass the trusted-renderer check, each with
 * `fallback`, which runs `original` for that call (its own sender check, decoder and work). For the Rust bridge,
 * which answers some groups in Rust and keeps the TypeScript handler as the fallback. `undefined` when `original` was
 * not made by the functions of this module.
 */
export function routedHandler(
  original: unknown,
  route: (event: IpcMainInvokeEvent, payload: unknown, fallback: () => unknown) => unknown,
): UntypedHandler | undefined {
  const call = typeof original === "function" ? handlerCallTable.get(original) : undefined;
  if (!call) return undefined;
  const routed: UntypedHandler = (channel) =>
    handleTrustedWithEvent(channel, passPayload, (event, payload) => route(event, payload, () => call(event, payload)));
  return described(routed, call, handlerGuards(original));
}

export function handler<Handler extends () => unknown>(
  implementation: Handler & TakesNoArguments<Handler>,
): BoundHandler<undefined, Awaited<ReturnType<Handler>>> {
  return described(
    (channel) => handleTrusted(channel, implementation),
    () => implementation(),
  );
}

export function payloadHandler<Payload, Result>(
  decode: PayloadDecoder<Payload>,
  implementation: (payload: Payload) => Result,
): BoundHandler<Payload, Awaited<Result>> {
  return described(
    (channel) => handleTrusted(channel, decode, implementation),
    (_event, payload) => implementation(decode(payload)),
    { decode: (value) => decode(value) },
  );
}

export function eventHandler<Handler extends (event: IpcMainInvokeEvent) => unknown>(
  implementation: Handler & TakesEventOnly<Handler>,
): BoundHandler<undefined, Awaited<ReturnType<Handler>>> {
  return described(
    (channel) => handleTrustedWithEvent(channel, implementation),
    (event) => implementation(event),
  );
}

export function eventPayloadHandler<Payload, Result>(
  decode: PayloadDecoder<Payload>,
  implementation: (event: IpcMainInvokeEvent, payload: Payload) => Result,
): BoundHandler<Payload, Awaited<Result>> {
  return described(
    (channel) => handleTrustedWithEvent(channel, decode, implementation),
    (event, payload) => implementation(event, decode(payload)),
    { decode: (value) => decode(value) },
  );
}

export function authorizedHandler<Payload, Result>(
  authorize: AuthorizeSender,
  decode: PayloadDecoder<Payload>,
  implementation: (event: IpcMainInvokeEvent, payload: Payload) => Result,
): BoundHandler<Payload, Awaited<Result>> {
  return described(
    (channel) => handleTrustedWithEvent(channel, authorize, decode, implementation),
    (event, payload) => {
      authorize(event);
      return implementation(event, decode(payload));
    },
    { authorize, decode: (value) => decode(value) },
  );
}

type RequestKeys<Group extends IpcEndpointGroup> = {
  [Key in keyof Group]: Group[Key] extends RequestEndpoint ? Key : never;
}[keyof Group];

type HandlerFor<Endpoint> =
  Endpoint extends RequestEndpoint<string, infer Payload, infer Result>
    ? [Payload] extends [Untyped]
      ? UntypedHandler
      : BoundHandler<Payload, Result>
    : never;

export type GroupHandlers<Group extends IpcEndpointGroup> = {
  readonly [Key in RequestKeys<Group>]: HandlerFor<Group[Key]>;
};

export type IpcGroupHandlers = { readonly [Group in keyof IpcEndpoints]: GroupHandlers<IpcEndpoints[Group]> };

function bindGroup(group: IpcEndpointGroup, handlers: Readonly<Record<string, UntypedHandler>>): void {
  for (const [name, endpoint] of Object.entries(group)) {
    if (endpoint.kind !== "request") continue;
    const handler = handlers[name];
    if (!handler) throw new Error(`The IPC endpoint ${name} has no handler.`);
    handler(endpoint.channel);
  }
}

export function registerIpcGroup<Name extends keyof IpcEndpoints>(
  name: Name,
  handlers: GroupHandlers<IpcEndpoints[Name]>,
): void;
export function registerIpcGroup(name: string, handlers: Readonly<Record<string, UntypedHandler>>): void {
  const groups: Readonly<Record<string, IpcEndpointGroup | undefined>> = IPC_ENDPOINTS;
  const group = groups[name];
  if (!group) throw new Error(`The IPC group ${name} does not exist.`);
  bindGroup(group, handlers);
}

export function registerIpcGroups(handlers: IpcGroupHandlers): void;
export function registerIpcGroups(handlers: Readonly<Record<string, Readonly<Record<string, UntypedHandler>>>>): void {
  const groups: Readonly<Record<string, IpcEndpointGroup>> = IPC_ENDPOINTS;
  for (const [name, group] of Object.entries(groups)) {
    const groupHandlers = handlers[name];
    if (!groupHandlers) throw new Error(`The IPC group ${name} has no handlers.`);
    bindGroup(group, groupHandlers);
  }
}
