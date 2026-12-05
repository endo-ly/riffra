import { clipDurationTicks } from '@/model/clip-time';
import { formatMusicalLength } from '@/model/time-format';
import type { ArrangementMutationResult, AudioClip, CreativeSession } from '@/model/generated';
import { MIX_GAIN_DB, MIX_PAN } from '@/model/mix';
import { formatGainDb, formatPan } from '@/model/mix';
import { useSession, useSessionContext } from '@/session/session-context';
import { useClipMixValue } from '@/features/inspector/hooks/useClipMixValue';
import {
  createAudioClipDrafts,
  fadeFramesFromMilliseconds,
  isFadeMilliseconds,
  type AudioClipDrafts,
} from '@/features/inspector/model/clip-drafts';
import { Icon } from '@/shared/ui/Icon';
import type { ContextMenuItem } from '@/shared/ui/ContextMenu';
import { MenuButton } from '@/shared/ui/MenuButton';
import clsx from 'clsx';
import { useEffect, useState, type CSSProperties } from 'react';
import { selectTrackColor } from '@/session/selectors';
import { ClipToggles } from './ClipToggles';
import styles from './Inspector.module.css';
import { MixValueField } from './MixValueField';
import { MusicalTimeField } from './MusicalTimeField';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';

interface AudioClipInspectorProps {
  session: CreativeSession;
  selectedClipIds: string[];
  setSelectedClipIds: (ids: string[]) => void;
  onSetLoopToClip?: (clip: AudioClip) => Promise<ArrangementMutationResult>;
}

export function AudioClipInspector(props: AudioClipInspectorProps) {
  const { api, commit: sessionCommit } = useSessionContext();
  const selected = props.session.arrangement.audioClips.filter((clip) =>
    props.selectedClipIds.includes(clip.id),
  );
  const clip = selected.length === 1 ? selected[0] : null;
  const trackColor = useSession((state) => (clip ? selectTrackColor(state, clip.trackId) : null));
  const [drafts, setDrafts] = useState<AudioClipDrafts | null>(
    clip ? createAudioClipDrafts(clip) : null,
  );
  const [message, setMessage] = useState<string | null>(null);

  // Re-seed drafts when the selected clip identity changes. We do NOT reseed
  // on every value change, so the user can finish typing before a blur fires
  // even if the canonical session updates from another source.
  useEffect(() => {
    setMessage(null);
    if (clip) setDrafts(createAudioClipDrafts(clip));
    else setDrafts(null);
  }, [clip?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const commit = (operation: Promise<ArrangementMutationResult>, afterSuccess?: () => void) => {
    setMessage(null);
    void sessionCommit(operation, { onError: setMessage }).then((result) => {
      if (result) afterSuccess?.();
    });
  };

  if (!clip || !drafts) {
    return null;
  }

  const seconds = clip.timelineDuration.frames / clip.timelineDuration.sampleRate;
  const recordingTake = clip.recordingTakeId
    ? props.session.arrangement.takes.find((take) => take.id === clip.recordingTakeId)
    : undefined;
  const patch = (fields: Record<string, unknown>) =>
    void commit(api.updateAudioClip(clip.id, fields));

  const tracks = props.session.arrangement.tracks;
  const trackName = tracks.find((track) => track.id === clip.trackId)?.name;

  const menuItems: ContextMenuItem[] = [
    {
      label: 'Duplicate',
      onClick: () => commit(api.duplicateAudioClip(clip.id)),
    },
    ...(props.onSetLoopToClip
      ? [
          {
            label: 'Loop to Clip',
            onClick: () => {
              const operation = props.onSetLoopToClip?.(clip);
              if (operation) commit(operation);
            },
          },
        ]
      : []),
    { separator: true },
    {
      label: 'Delete',
      danger: true,
      onClick: () =>
        commit(api.removeTimelineClips([clip.id], []), () => props.setSelectedClipIds([])),
    },
  ];

  return (
    <div className={styles.inspector} style={{ '--track-color': trackColor } as CSSProperties}>
      <div className={styles.identity}>
        <span className={styles.identityTile}>
          <Icon name="wave" />
        </span>
        <div className={styles.identityBlock}>
          <input
            className={styles.identityName}
            aria-label="Clip name"
            value={drafts.name}
            onChange={(event) => setDrafts({ ...drafts, name: event.currentTarget.value })}
            onBlur={() => {
              const name = drafts.name.trim();
              if (name && name !== clip.name) patch({ name });
            }}
          />
          <small>Audio clip{trackName && ` · ${trackName}`}</small>
        </div>
        <div className={styles.identityTools}>
          <ClipToggles
            muted={clip.muted}
            loopEnabled={clip.loopEnabled}
            onToggleMuted={() => commit(api.updateAudioClip(clip.id, { muted: !clip.muted }))}
            onToggleLoop={() =>
              commit(api.updateAudioClip(clip.id, { loopEnabled: !clip.loopEnabled }))
            }
          />
          <MenuButton label="Clip actions" items={menuItems} />
        </div>
      </div>

      <section className={styles.section}>
        <header className={styles.sectionHeader}>
          <strong>TIMING</strong>
          <span className={styles.headerMeta}>
            {seconds.toFixed(3)} s · {clip.sourceRange.start.toLocaleString()}–
            {clip.sourceRange.end.toLocaleString()}
          </span>
        </header>
        <div className={styles.fieldPair}>
          <MusicalTimeField
            label="Start"
            kind="position"
            ticks={clip.startTick}
            timebase={props.session.arrangement.timebase}
            onCommit={(startTick) => patch({ startTick })}
          />
          <div className={clsx(styles.inlineField, styles.readonly)}>
            <span>Length</span>
            <output>
              {formatMusicalLength(
                clipDurationTicks(clip, props.session.arrangement.timebase),
                props.session.arrangement.timebase,
              )}
            </output>
          </div>
        </div>
      </section>

      {recordingTake?.rawAudio && recordingTake.processedAudio && (
        <section className={styles.section}>
          <header className={styles.sectionHeader}>
            <strong>SOURCE</strong>
            <span className={styles.headerMeta}>CLIP ONLY</span>
          </header>
          <div className={styles.segmented} role="group" aria-label="Clip recording source">
            {(['raw', 'processed'] as const).map((variant) => (
              <button
                key={variant}
                type="button"
                aria-pressed={clip.takeVariant === variant}
                onClick={() => void commit(api.setAudioClipTakeVariant(clip.id, variant))}
              >
                {variant === 'raw' ? 'Raw' : 'Processed'}
              </button>
            ))}
          </div>
        </section>
      )}

      <section className={styles.section} aria-label="Clip mix">
        <div className={styles.rows}>
          <AudioClipMixFields
            key={clip.id}
            clip={clip}
            sessionId={props.session.sessionId}
            onError={setMessage}
          />
        </div>
      </section>

      <section className={styles.section}>
        <header className={styles.sectionHeader}>
          <strong>FADES</strong>
        </header>
        <div className={styles.fieldPair}>
          <label className={styles.inlineField}>
            <span>In</span>
            <input
              type="number"
              min="0"
              max={seconds * 1000}
              step="1"
              value={drafts.fadeInMs}
              onChange={(event) => setDrafts({ ...drafts, fadeInMs: event.currentTarget.value })}
              onBlur={() => {
                if (!isFadeMilliseconds(drafts.fadeInMs)) return;
                const frames = fadeFramesFromMilliseconds(drafts.fadeInMs, clip.sourceSampleRate);
                if (frames !== clip.fadeIn.frames)
                  patch({ fadeIn: { frames, sampleRate: clip.sourceSampleRate } });
              }}
            />
            <small>ms</small>
          </label>
          <label className={styles.inlineField}>
            <span>Out</span>
            <input
              type="number"
              min="0"
              max={seconds * 1000}
              step="1"
              value={drafts.fadeOutMs}
              onChange={(event) => setDrafts({ ...drafts, fadeOutMs: event.currentTarget.value })}
              onBlur={() => {
                if (!isFadeMilliseconds(drafts.fadeOutMs)) return;
                const frames = fadeFramesFromMilliseconds(drafts.fadeOutMs, clip.sourceSampleRate);
                if (frames !== clip.fadeOut.frames)
                  patch({ fadeOut: { frames, sampleRate: clip.sourceSampleRate } });
              }}
            />
            <small>ms</small>
          </label>
        </div>
        <div
          className={clsx(styles.segmented, styles.segmentedGap)}
          aria-label="Fade shape"
          role="group"
        >
          {(['linear', 'equalPower', 'smooth'] as const).map((shape) => (
            <button
              key={shape}
              type="button"
              aria-pressed={(clip.fadeShape ?? 'equalPower') === shape}
              onClick={() => patch({ fadeShape: shape })}
            >
              {shape === 'linear' ? 'Linear' : shape === 'equalPower' ? 'Equal' : 'Smooth'}
            </button>
          ))}
        </div>
      </section>

      {message && (
        <div className={styles.messageSlot}>
          <InlineMessage tone="danger">{message}</InlineMessage>
        </div>
      )}
    </div>
  );
}

function AudioClipMixFields({
  clip,
  sessionId,
  onError,
}: {
  clip: AudioClip;
  sessionId: string;
  onError: (message: string) => void;
}) {
  const gain = useClipMixValue(clip, sessionId, 'gainDb', onError);
  const pan = useClipMixValue(clip, sessionId, 'pan', onError);

  return (
    <>
      <MixValueField
        label="Gain"
        name="Clip gain"
        control={gain}
        range={MIX_GAIN_DB}
        fillOrigin={MIX_GAIN_DB.min}
        format={formatGainDb}
      />
      <MixValueField
        label="Pan"
        name="Clip pan"
        control={pan}
        range={MIX_PAN}
        fillOrigin={0}
        format={formatPan}
      />
    </>
  );
}
