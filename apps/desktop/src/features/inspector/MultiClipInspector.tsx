import { timelineObjectEndTick } from '@/model/clip-time';
import type { ArrangementMutationResult, ClipId, CreativeSession } from '@/model/generated';
import { useSessionApi, useSessionCommand } from '@/session';
import { Icon } from '@/shared/ui/Icon';
import clsx from 'clsx';
import { useMemo, useState } from 'react';
import sharedStyles from './Inspector.module.css';
import styles from './MultiClipInspector.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

interface MultiClipInspectorProps {
  session: CreativeSession;
  selectedAudioClipIds: ClipId[];
  selectedMidiClipIds: ClipId[];
  setSelectedClipIds: (ids: ClipId[]) => void;
}

export function MultiClipInspector(props: MultiClipInspectorProps) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const [message, setMessage] = useState<string | null>(null);
  const audioClips = useMemo(
    () =>
      props.session.arrangement.audioClips.filter((clip) =>
        props.selectedAudioClipIds.includes(clip.id),
      ),
    [props.selectedAudioClipIds, props.session.arrangement.audioClips],
  );
  const midiClips = useMemo(
    () =>
      props.session.arrangement.midiClips.filter((clip) =>
        props.selectedMidiClipIds.includes(clip.id),
      ),
    [props.selectedMidiClipIds, props.session.arrangement.midiClips],
  );
  const selectedClips = [...audioClips, ...midiClips];

  const run = (operation: Promise<ArrangementMutationResult>, onSuccess?: () => void) => {
    setMessage(null);
    void sessionCommit(operation, { onError: setMessage }).then((result) => {
      if (result) onSuccess?.();
    });
  };

  if (selectedClips.length < 2) return null;

  const duplicate = () => {
    const target = Math.max(
      ...selectedClips.map((clip) =>
        timelineObjectEndTick(clip, props.session.arrangement.timebase),
      ),
    );
    run(api.pasteTimelineClips(props.selectedAudioClipIds, props.selectedMidiClipIds, target));
  };

  const summary = [audioClips.length, midiClips.length];
  return (
    <div className={sharedStyles.inspector}>
      <div className={sharedStyles.identity}>
        <span className={sharedStyles.identityTile}>
          <Icon name="copy" />
        </span>
        <div className={sharedStyles.identityBlock}>
          <strong>{selectedClips.length} clips selected</strong>
          <small>
            {summary[0]} audio · {summary[1]} midi
          </small>
        </div>
      </div>
      <section className={sharedStyles.section}>
        <div className={styles.buttonRow}>
          {selectedClips.length === 2 && audioClips.length === 2 && (
            <button
              type="button"
              className={clsx(sharedStyles.smallButton, sharedStyles.accent)}
              onClick={() => {
                const [first, second] = audioClips;
                if (first && second) run(api.crossfadeAudioClips(first.id, second.id));
              }}
            >
              Crossfade
            </button>
          )}
          <button type="button" className={sharedStyles.smallButton} onClick={duplicate}>
            Duplicate
          </button>
          <button
            type="button"
            className={clsx(sharedStyles.smallButton, styles.danger)}
            onClick={() =>
              run(
                api.removeTimelineClips(props.selectedAudioClipIds, props.selectedMidiClipIds),
                () => props.setSelectedClipIds([]),
              )
            }
          >
            Delete
          </button>
        </div>
      </section>
      {message && (
        <div className={sharedStyles.messageSlot}>
          <InlineMessage tone="danger">{message}</InlineMessage>
        </div>
      )}
    </div>
  );
}
