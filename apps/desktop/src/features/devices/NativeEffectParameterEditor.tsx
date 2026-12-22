import { useMemo } from 'react';
import type {
  SidechainSendId,
  DeviceId,
  Arrangement,
  ArrangementMutationResult,
  AutomationLane,
  DeviceParameterInfo,
  EffectOwner,
  InternalEffectType,
  InternalParamValue,
} from '@/model/generated';
import { useMirror, useSessionApi } from '@/session';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { DeviceSidechainEditor } from './DeviceSidechainEditor';
import { NativeEffectModeSelect } from '@/shared/ui/devices/NativeEffectModeSelect';
import { NativeParameterList } from './NativeParameterControls';
import { useNativeEffectDetails } from './hooks/useNativeEffectDetails';
import styles from './Devices.module.css';
import paramStyles from '@/shared/ui/devices/DeviceParameters.module.css';

interface NativeEffectParameterEditorProps {
  owner: EffectOwner;
  deviceId: DeviceId;
  name: string;
  effectType: InternalEffectType;
  /** Committed parameter map; the catalog list is re-read when it changes. */
  sourceParams: Readonly<Record<string, InternalParamValue>>;
  automationLanes: AutomationLane[];
  arrangement: Arrangement;
  commit: (operation: Promise<ArrangementMutationResult>) => void;
  onError: (message: string) => void;
  onOpenAutomation: (parameter: DeviceParameterInfo) => void;
  onOpenSidechainAutomation: (sidechainSendId: SidechainSendId) => void;
}

/** Parameters of one native effect: catalog rows, live preview, one commit per edit. */
export function NativeEffectParameterEditor(props: NativeEffectParameterEditorProps) {
  const api = useSessionApi();
  const playing = useMirror((mirror) => mirror.transportStatus?.state === 'playing');
  const automated = useMemo(
    () =>
      props.automationLanes.some(
        (lane) => lane.target.kind === 'deviceParameter' && lane.target.deviceId === props.deviceId,
      ),
    [props.automationLanes, props.deviceId],
  );
  const automationReadActive = playing && automated;
  const { details, loading, error, saving, mutate } = useNativeEffectDetails(
    props.owner,
    props.deviceId,
    JSON.stringify(props.sourceParams),
  );
  const disabled = loading || saving || automationReadActive;
  const commitParameter = (parameter: DeviceParameterInfo, normalizedValue: number) => {
    void mutate(() =>
      api.setDeviceParameter(props.owner, props.deviceId, parameter.index, normalizedValue),
    );
  };
  const selectMode = (effectType: InternalEffectType) => {
    void mutate(() => api.setNativeEffectParams(props.owner, props.deviceId, {}, effectType));
  };
  return (
    <section
      className={styles.details}
      aria-label="Native effect parameters"
      aria-busy={loading || saving}
    >
      <header className={paramStyles.detailsHeader}>
        <strong>{props.name}</strong>
        <NativeEffectModeSelect
          effectType={props.effectType}
          disabled={disabled}
          onChange={selectMode}
        />
        <span className={styles.notice}>Native effect</span>
      </header>
      {loading && (
        <p className={styles.notice} role="status">
          Loading parameters…
        </p>
      )}
      {automationReadActive && (
        <InlineMessage tone="info">
          Automation Read is active. Stop playback to edit device state.
        </InlineMessage>
      )}
      {error && <InlineMessage tone="danger">{error}</InlineMessage>}
      {details && (
        <DeviceSidechainEditor
          arrangement={props.arrangement}
          owner={props.owner}
          deviceId={props.deviceId}
          capabilities={details.inspection.capabilities.sidechain}
          isInstrument={false}
          commit={props.commit}
          onOpenAutomation={props.onOpenSidechainAutomation}
        />
      )}
      <NativeParameterList
        parameters={details?.parameters ?? []}
        owner={props.owner}
        deviceId={props.deviceId}
        automationLanes={props.automationLanes}
        timebase={props.arrangement.timebase}
        disabled={disabled}
        onError={props.onError}
        onOpenAutomation={props.onOpenAutomation}
        onCommit={commitParameter}
      />
    </section>
  );
}
