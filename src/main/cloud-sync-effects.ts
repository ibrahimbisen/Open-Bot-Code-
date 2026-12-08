import { Schema } from "effect";
import { causeHelpers } from "../backend/effect-boundary";

export class CloudSyncOperationError extends Schema.TaggedError<CloudSyncOperationError>()("CloudSyncOperationError", {
  cause: Schema.Defect(),
}) {}

export const {
  io: cloudSyncCall,
  sync: cloudSyncDecode,
  rewrap: toCloudSyncOperationError,
} = causeHelpers(CloudSyncOperationError);
