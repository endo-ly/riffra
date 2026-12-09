import type { Arrangement, AutomationLane, MixBus, MixBusKind } from '@/model/generated';

export interface TrackMixAutomationLanes {
  volume?: AutomationLane;
  pan?: AutomationLane;
}

export interface MixerIndex {
  readonly trackLanes: ReadonlyMap<string, TrackMixAutomationLanes>;
  readonly busNames: ReadonlyMap<string, string>;
  readonly sendCounts: ReadonlyMap<string, number>;
  readonly automatedBusIds: ReadonlySet<string>;
  readonly busesByKind: Record<MixBusKind, readonly MixBus[]>;
}

/** Builds O(1) lookup tables for mixer channel strips from the arrangement. */
export function indexMixer(
  automationLanes: Arrangement['automationLanes'],
  buses: Arrangement['mixer']['buses'],
  sends: Arrangement['mixer']['sends'],
): MixerIndex {
  const trackLanes = new Map<string, TrackMixAutomationLanes>();
  const automatedBusIds = new Set<string>();
  for (const lane of automationLanes) {
    if (lane.target.kind === 'trackMix') {
      const lanes = trackLanes.get(lane.target.trackId) ?? {};
      lanes[lane.target.parameter] = lane;
      trackLanes.set(lane.target.trackId, lanes);
    } else if (lane.target.kind === 'busMix') {
      automatedBusIds.add(lane.target.busId);
    }
  }
  const sendCounts = new Map<string, number>();
  for (const send of sends) {
    sendCounts.set(send.trackId, (sendCounts.get(send.trackId) ?? 0) + 1);
  }
  const busNames = new Map<string, string>();
  const group: MixBus[] = [];
  const returnBuses: MixBus[] = [];
  for (const bus of buses) {
    busNames.set(bus.id, bus.name);
    if (bus.kind === 'group') group.push(bus);
    else returnBuses.push(bus);
  }
  return {
    trackLanes,
    busNames,
    sendCounts,
    automatedBusIds,
    busesByKind: { group, return: returnBuses },
  };
}
