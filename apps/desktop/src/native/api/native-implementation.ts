import type { HostBridge } from '@/native/invoke';
import type { NativeApi } from '@/native/native-api';
import { createAnalysisApi } from './analysis';
import { createAudioApi } from './audio';
import { createAuditionApi } from './audition';
import { createAutomationApi } from './automation';
import { createBootstrapApi } from './bootstrap';
import type { BrowserAccessApi } from './browser-access';
import { createClipApi } from './clips';
import { createDeviceApi } from './devices';
import { createEventApi } from './events';
import { createHostConnectionApi } from './host-connection';
import { createInstrumentLibraryApi } from './instruments';
import { createJobApi } from './jobs';
import { createLibraryApi } from './library';
import { createMidiNoteApi } from './midi-notes';
import { createMissingDependencyApi } from './missing';
import { createMixerApi } from './mixer';
import { createProjectApi } from './project';
import { createRecordingApi } from './recording';
import { createRenderApi } from './render';
import { createRigApi } from './rig';
import { createTakeApi } from './takes';
import { createTimelineApi } from './timeline';
import { createTrackApi } from './tracks';
import { createTransportApi } from './transport';
import type { UpdaterApi } from './updater';

export function createNativeApi(
  bridge: HostBridge,
  updater: UpdaterApi,
  browserAccess: BrowserAccessApi,
): NativeApi {
  return {
    atComputer: bridge.atComputer,
    output: bridge.output,
    ...createClipApi(bridge),
    ...createTrackApi(bridge),
    ...createTimelineApi(bridge),
    ...createMidiNoteApi(bridge),
    ...createTakeApi(bridge),
    ...createAutomationApi(bridge),
    ...createMixerApi(bridge),
    ...createDeviceApi(bridge),
    ...createLibraryApi(bridge),
    ...createInstrumentLibraryApi(bridge),
    ...createProjectApi(bridge),
    ...createAudioApi(bridge),
    ...createAuditionApi(bridge),
    ...createBootstrapApi(bridge),
    ...createAnalysisApi(bridge),
    ...createJobApi(bridge),
    ...createMissingDependencyApi(bridge),
    ...createRigApi(bridge),
    ...createRecordingApi(bridge),
    ...createRenderApi(bridge),
    ...createTransportApi(bridge),
    ...browserAccess,
    ...updater,
    ...createEventApi(bridge),
    ...createHostConnectionApi(bridge),
  };
}
