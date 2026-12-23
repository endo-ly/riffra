import type {
  AssetId,
  AutomationLaneId,
  ClipId,
  DeviceId,
  RecordingSessionId,
  SendId,
  SidechainSendId,
  TakeId,
  TrackId,
} from './generated';

export const asTrackId = (id: string): TrackId => id as TrackId;
export const asClipId = (id: string): ClipId => id as ClipId;
export const asDeviceId = (id: string): DeviceId => id as DeviceId;
export const asAssetId = (id: string): AssetId => id as AssetId;
export const asSendId = (id: string): SendId => id as SendId;
export const asSidechainSendId = (id: string): SidechainSendId => id as SidechainSendId;
export const asTakeId = (id: string): TakeId => id as TakeId;
export const asAutomationLaneId = (id: string): AutomationLaneId => id as AutomationLaneId;
export const asRecordingSessionId = (id: string): RecordingSessionId => id as RecordingSessionId;

/** Typed keys of a Record with branded keys, where `Object.keys` would yield `string[]`. */
export function typedKeys<K extends string>(record: Partial<Record<K, unknown>>): K[] {
  return Object.keys(record) as K[];
}
