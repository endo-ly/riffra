import type { AudioStatus, RecordingSessionId, RecordingStopResult } from '@/model/generated';
import type { HostBridge } from '@/native/invoke';

export interface RecordingApi {
  startArrangeRecording(): Promise<AudioStatus>;
  recordAnotherTake(recordingSessionId: RecordingSessionId): Promise<AudioStatus>;
  stopArrangeRecording(): Promise<RecordingStopResult>;
}

export function createRecordingApi(bridge: HostBridge): RecordingApi {
  async function startArrangeRecording(): Promise<AudioStatus> {
    return bridge.dispatchControl({
      command: 'record.start',
      params: { recordingSessionId: null },
    });
  }

  function recordAnotherTake(recordingSessionId: RecordingSessionId): Promise<AudioStatus> {
    return bridge.dispatchControl({ command: 'record.start', params: { recordingSessionId } });
  }

  async function stopArrangeRecording(): Promise<RecordingStopResult> {
    return bridge.dispatchControl({ command: 'record.stop', params: {} });
  }

  return {
    startArrangeRecording,
    recordAnotherTake,
    stopArrangeRecording,
  };
}
