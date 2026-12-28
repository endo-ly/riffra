import type {
  TrackId,
  BackgroundJobStatus,
  CreativeSession,
  LoudnessMastering,
  RenderRange,
  ScoreDiagnostic,
  WorkState,
} from '@/model/generated';
import { chooseRenderDirectory, saveRenderWav } from '@/native/dialog';
import { errorText } from '@/shared/errors';
import { useMirror, useSessionActions, useSessionApi, useSessionCommand } from '@/session';
import controls from '@/shared/ui/controls.module.css';
import { Icon } from '@/shared/ui/Icon';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import styles from './Render.module.css';
import { Dialog, DialogRow, DialogSection } from '@/shared/ui/Dialog';
import { fileName } from '@/shared/path';
import { RenderHistoryPanel } from './RenderHistoryPanel';
import { RenderMeasurements } from './RenderMeasurements';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import { ScoreDiagnostics } from '@/shared/ui/ScoreDiagnostics';
import { scoreNotReflected } from '@/features/render/model/score-not-reflected';
import { sameMixdownForm, type MixdownForm } from '@/features/render/model/mixdown-settings';
import { asTrackId } from '@/model/ids';

interface Props {
  session: CreativeSession;
  work: WorkState;
  onClose: () => void;
}

interface NumberFieldProps {
  label: string;
  /** Full accessible name; the visible label relies on its section for context. */
  name: string;
  unit: string;
  value: number | null;
  min?: number;
  max?: number;
  required?: boolean;
  onChange: (value: number | null) => void;
}

/** A labelled number in a well, its unit trailing the value. */
function NumberField({ required = true, ...props }: NumberFieldProps) {
  return (
    <label className={styles.numberField}>
      <span>{props.label}</span>
      <span className={styles.numberWell}>
        <input
          type="number"
          aria-label={props.name}
          min={props.min}
          max={props.max}
          step={0.1}
          required={required}
          value={props.value !== null && Number.isFinite(props.value) ? props.value : ''}
          onChange={(e) =>
            props.onChange(e.currentTarget.value === '' ? null : e.currentTarget.valueAsNumber)
          }
        />
        <small>{props.unit}</small>
      </span>
    </label>
  );
}

const RANGES: readonly [RenderRange['kind'], string][] = [
  ['entireArrangement', 'Entire arrangement'],
  ['loopRange', 'Loop range'],
];

const OUTPUTS: readonly [boolean, string][] = [
  [false, 'Stereo mix'],
  [true, 'Aligned Track stems'],
];

export function MixdownDialog(props: Props) {
  const api = useSessionApi();
  const sessionCommit = useSessionCommand();
  const { mixdown } = props.session.settings;
  const { tailSeconds } = props.work.render;
  const canonical = useMemo<MixdownForm>(
    () => ({ ...mixdown, tailSeconds }),
    [mixdown, tailSeconds],
  );
  const [enabled, setEnabled] = useState(canonical.mastering !== null);
  const [target, setTarget] = useState<LoudnessMastering>(
    canonical.mastering ?? { integratedLufs: -14, truePeakDb: -1, loudnessRangeLu: 11 },
  );
  const [tail, setTail] = useState(canonical.tailSeconds);
  const [fade, setFade] = useState(canonical.fadeOutSeconds);
  const [range, setRange] = useState<RenderRange['kind']>('entireArrangement');
  const [trackId, setTrackId] = useState<TrackId | ''>('');
  const [stems, setStems] = useState(false);
  const [outputPath, setOutputPath] = useState('');
  const { jobs } = useSessionActions();
  const foreground = useMirror((mirror) =>
    mirror.foregroundJobId ? mirror.jobsById[mirror.foregroundJobId] : undefined,
  );
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [job, setJob] = useState<BackgroundJobStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [scoreProblems, setScoreProblems] = useState<ScoreDiagnostic[] | null>(null);
  const formId = useId();
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const form = useMemo<MixdownForm>(
    () => ({
      ...canonical,
      tailSeconds: tail,
      fadeOutSeconds: fade,
      mastering: enabled ? target : null,
    }),
    [canonical, enabled, fade, tail, target],
  );
  useEffect(() => {
    if (dirty && sameMixdownForm(form, canonical)) setDirty(false);
  }, [canonical, dirty, form]);
  useEffect(() => {
    if (dirty) return;
    setEnabled(canonical.mastering !== null);
    if (canonical.mastering) setTarget(canonical.mastering);
    setTail(canonical.tailSeconds);
    setFade(canonical.fadeOutSeconds);
  }, [canonical, dirty]);
  // The status stays on screen after the job leaves the foreground.
  useEffect(() => {
    if (foreground) setJob(foreground);
  }, [foreground]);
  const active = Boolean(
    foreground && ['queued', 'running', 'cancelling'].includes(foreground.state),
  );
  const busy = saving || active;
  const chooseOutput = async () => {
    try {
      const path = stems ? await chooseRenderDirectory() : await saveRenderWav('riffra-render');
      if (path) setOutputPath(path);
    } catch (failure) {
      setError(errorText(failure));
    }
  };

  const save = async (render: boolean, allowStaleScore = false) => {
    if (busy) return;
    setSaving(true);
    setError(null);
    setScoreProblems(null);
    try {
      if (!sameMixdownForm(form, canonical)) {
        const result = await sessionCommit(api.setRenderSettings(form));
        if (!alive.current || !result || result.projection.state === 'failed') return;
      }
      setDirty(false);
      if (render) {
        const renderRange: RenderRange =
          range === 'loopRange' ? { kind: range } : { kind: 'entireArrangement' };
        const start: () => Promise<
          Extract<BackgroundJobStatus, { kind: 'render' | 'renderStems' }>
        > = stems
          ? () =>
              api.startStemRenderJob({
                allTracks: !trackId,
                trackIds: trackId ? [trackId] : [],
                range: renderRange,
                outputDirectory: outputPath || null,
                allowStaleScore,
              })
          : () =>
              api.startRenderJob(
                {
                  range: renderRange,
                  trackId: trackId || null,
                  normalize: false,
                  outputPath: outputPath || null,
                },
                allowStaleScore,
              );
        await jobs.run(
          start,
          () => undefined,
          (message, cause) => {
            if (!alive.current) return;
            setError(message);
            setScoreProblems(scoreNotReflected(cause));
          },
        );
      }
    } catch (failure) {
      if (alive.current) setError(errorText(failure));
    } finally {
      if (alive.current) setSaving(false);
    }
  };
  const cancel = () => jobs.cancel();
  const result =
    job?.state === 'completed' && (job.kind === 'render' || job.kind === 'renderStems')
      ? job.result
      : null;
  const progress = job?.progress ?? null;
  return (
    <Dialog
      label="Mixdown"
      title="Mixdown"
      subtitle="Render to WAV"
      icon="wave"
      closeDisabled={busy}
      onClose={props.onClose}
      footer={
        <>
          <div className={styles.status}>
            {job && job.state !== 'failed' && (
              <>
                <span className={styles.statusLine} role="status">
                  <span>{job.message}</span>
                  {progress !== null && <output>{Math.round(progress * 100)}%</output>}
                </span>
                {active && (
                  <span className={styles.progress}>
                    <i style={{ width: `${(progress ?? 0) * 100}%` }} />
                  </span>
                )}
              </>
            )}
            {job?.state === 'failed' && <InlineMessage tone="danger">{job.message}</InlineMessage>}
            {error && !scoreProblems && <InlineMessage tone="danger">{error}</InlineMessage>}
            {scoreProblems && (
              <InlineMessage tone="danger">
                The Score file could not be applied, so nothing was rendered.
                <ScoreDiagnostics diagnostics={scoreProblems} />
                <button
                  type="button"
                  className={controls.smallButton}
                  disabled={busy}
                  onClick={() => void save(true, true)}
                >
                  Render the current song
                </button>
              </InlineMessage>
            )}
          </div>
          {active ? (
            <button
              type="button"
              className={controls.smallButton}
              disabled={job?.state === 'cancelling'}
              onClick={() => void cancel()}
            >
              Cancel render
            </button>
          ) : (
            <button
              type="submit"
              form={formId}
              value="save"
              className={controls.smallButton}
              disabled={busy}
            >
              Save settings
            </button>
          )}
          <button
            type="submit"
            form={formId}
            value="render"
            className={controls.primaryButton}
            disabled={busy}
          >
            Save and render
          </button>
        </>
      }
    >
      <form
        id={formId}
        onSubmit={(e) => {
          e.preventDefault();
          void save((e.nativeEvent as SubmitEvent).submitter?.getAttribute('value') === 'render');
        }}
      >
        <fieldset disabled={busy} className={styles.fieldset}>
          <DialogSection title="Render">
            <DialogRow label="Range">
              <div className={controls.segmented} role="group" aria-label="Range">
                {RANGES.map(([kind, label]) => (
                  <button
                    key={kind}
                    type="button"
                    aria-pressed={range === kind}
                    onClick={() => setRange(kind)}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </DialogRow>
            <DialogRow label="Source">
              <select
                className={controls.control}
                aria-label="Source"
                value={trackId}
                onChange={(e) =>
                  setTrackId(e.currentTarget.value && asTrackId(e.currentTarget.value))
                }
              >
                <option value="">All Tracks</option>
                {props.session.arrangement.tracks.map((track) => (
                  <option key={track.id} value={track.id}>
                    {track.name}
                  </option>
                ))}
              </select>
            </DialogRow>
            <DialogRow label="Output">
              <div className={controls.segmented} role="group" aria-label="Output">
                {OUTPUTS.map(([value, label]) => (
                  <button
                    key={label}
                    type="button"
                    aria-pressed={stems === value}
                    onClick={() => {
                      if (stems === value) return;
                      setStems(value);
                      setOutputPath('');
                    }}
                  >
                    {label}
                  </button>
                ))}
              </div>
            </DialogRow>
            <DialogRow label={stems ? 'Stem folder' : 'WAV file'}>
              <div className={styles.destination}>
                <span className={styles.path} title={outputPath || undefined}>
                  {outputPath ? (
                    <code>{outputPath}</code>
                  ) : (
                    <em>Keep output in the Riffra render store only</em>
                  )}
                </span>
                {outputPath && (
                  <button
                    type="button"
                    className={controls.iconButton}
                    aria-label="Clear output"
                    title="Keep output in the Riffra render store only"
                    onClick={() => setOutputPath('')}
                  >
                    <Icon name="close" />
                  </button>
                )}
                <button
                  type="button"
                  className={controls.smallButton}
                  onClick={() => void chooseOutput()}
                >
                  <Icon name="folder" />
                  Choose output
                </button>
              </div>
            </DialogRow>
            {stems && (
              <p className={controls.hint}>
                Stems include track effects, volume and pan. Group, Return and Master processing are
                excluded.
              </p>
            )}
          </DialogSection>
          <DialogSection
            title="Loudness Target"
            action={
              <input
                type="checkbox"
                role="switch"
                className={controls.switch}
                aria-label="Loudness Target"
                checked={enabled}
                onChange={(e) => {
                  setEnabled(e.currentTarget.checked);
                  setDirty(true);
                }}
              />
            }
          >
            <p className={controls.hint}>
              The finished file is measured against this target. The audio is not changed; use a
              Limiter on the Master to set the level.
            </p>
            <fieldset disabled={!enabled} className={styles.numbers}>
              <NumberField
                label="Integrated target"
                name="Target Integrated LUFS"
                unit="LUFS"
                min={-70}
                max={-5}
                value={target.integratedLufs}
                onChange={(value) => {
                  setDirty(true);
                  setTarget({ ...target, integratedLufs: value ?? NaN });
                }}
              />
              <NumberField
                label="True Peak ceiling"
                name="True Peak ceiling (dBTP)"
                unit="dBTP"
                min={-9}
                max={0}
                value={target.truePeakDb}
                onChange={(value) => {
                  setDirty(true);
                  setTarget({ ...target, truePeakDb: value ?? NaN });
                }}
              />
              <NumberField
                label="Range ceiling · monitor only"
                name="Loudness Range ceiling, monitor only (LU)"
                unit="LU"
                min={0}
                required={false}
                value={target.loudnessRangeLu}
                onChange={(value) => {
                  setDirty(true);
                  setTarget({ ...target, loudnessRangeLu: value });
                }}
              />
            </fieldset>
          </DialogSection>
          <DialogSection title="Ending">
            <div className={styles.numbers}>
              <NumberField
                label="Tail"
                name="Tail (seconds)"
                unit="s"
                min={0}
                value={tail}
                onChange={(value) => {
                  setDirty(true);
                  setTail(value ?? NaN);
                }}
              />
              <NumberField
                label="Fade out"
                name="Fade out (seconds)"
                unit="s"
                min={0}
                value={fade}
                onChange={(value) => {
                  setDirty(true);
                  setFade(value ?? NaN);
                }}
              />
            </div>
          </DialogSection>
        </fieldset>
      </form>
      {result && (
        <DialogSection title="Last render">
          {'stems' in result ? (
            <>
              {result.warnings.map((warning) => (
                <InlineMessage key={warning} tone="warning">
                  {warning}
                </InlineMessage>
              ))}
              {result.stems.map((stem) => (
                <article key={stem.trackId} className={styles.result}>
                  <header>
                    <strong>{stem.trackName}</strong>
                    <small title={stem.path}>{stem.path}</small>
                  </header>
                  <RenderMeasurements value={stem.measurements} warnings={stem.warnings} />
                </article>
              ))}
            </>
          ) : (
            <article className={styles.result}>
              <header>
                <strong>{fileName(result.path)}</strong>
                <small title={result.path}>{result.path}</small>
              </header>
              <RenderMeasurements value={result.measurements} warnings={result.warnings} />
              {result.mastering && (
                <p className={controls.hint}>
                  Target {result.mastering.target.integratedLufs} LUFS · Completed{' '}
                  {(
                    result.mastering.target.integratedLufs +
                    result.mastering.deviation.integratedLufs
                  ).toFixed(2)}{' '}
                  LUFS
                </p>
              )}
            </article>
          )}
        </DialogSection>
      )}
      <RenderHistoryPanel refreshToken={job?.state === 'completed' ? job.id : ''} />
    </Dialog>
  );
}
