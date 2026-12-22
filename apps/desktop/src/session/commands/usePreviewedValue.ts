import { useCallback, useEffect, useRef, useState } from 'react';
import type { ArrangementMutationResult, ClientCanonicalState } from '@/model/generated';
import {
  initialPreviewState,
  previewValue,
  reducePreview,
  type PreviewEffect,
  type PreviewEvent,
} from '@/model/preview-machine';
import { logNativeError } from '@/native/invoke';
import { useMirror, useSessionContext } from '../session-context';
import { selectCanonical } from '../mirror/selectors';

interface PreviewedValueOptions {
  /** Committed value shown while nothing is being edited. */
  value: number;
  /** Session and target being edited; a change drops the edit in progress. */
  sessionId: string;
  target: string;
  /** Reads the committed value from the latest accepted canonical state. */
  read?: (canonical: ClientCanonicalState) => number | undefined;
  submit?: (value: number) => Promise<ArrangementMutationResult>;
  /** Commits without a canonical session mutation, returning whether it succeeded. */
  commitValue?: (value: number) => Promise<boolean>;
  /** Sends a Runtime-only value while dragging; omitted for values without a preview. */
  preview?: (value: number) => Promise<unknown>;
  disabled?: boolean;
  onError?: (message: string) => void;
}

export interface PreviewedValue {
  /** The value to show: the edited value while editing, otherwise the committed one. */
  value: number;
  begin(): void;
  change(value: number): void;
  commit(value: number): Promise<void>;
  cancel(): void;
}

/** Runs the effects of one value's Runtime preview and canonical commit. */
export function usePreviewedValue(options: PreviewedValueOptions): PreviewedValue {
  const { commit: sessionCommit, store } = useSessionContext();
  const auditioning = useMirror((mirror) => mirror.audition.state !== 'idle');
  const [value, setValue] = useState(options.value);
  const latest = useRef(options);
  const machine = useRef(initialPreviewState(options.value, !!options.disabled));
  // The preview function of the target being edited, which outlives a target change.
  const scope = useRef({
    sessionId: options.sessionId,
    target: options.target,
    preview: options.preview,
  });
  const chain = useRef<Promise<unknown>>(Promise.resolve());
  const timer = useRef<number | undefined>(undefined);
  const disposed = useRef(false);

  latest.current = options;
  if (scope.current.sessionId === options.sessionId && scope.current.target === options.target)
    scope.current.preview = options.preview;

  const send = useCallback((next: number, version: number, restoring: boolean) => {
    const { preview } = scope.current;
    chain.current = chain.current
      .then(async () => {
        if (
          machine.current.version !== version ||
          (!restoring && (disposed.current || latest.current.disabled)) ||
          !Number.isFinite(next)
        )
          return;
        await preview?.(next);
      })
      .catch(logNativeError('previewValue'));
    return chain.current;
  }, []);

  const dispatchRef = useRef<(event: PreviewEvent) => Promise<void>>(() => Promise.resolve());

  const submit = useCallback(
    async (next: number, interactionId: number) => {
      const { commitValue, sessionId, target, read, onError } = latest.current;
      const submitValue = latest.current.submit;
      await chain.current;
      const stale = () => {
        const { phase } = machine.current;
        return (
          disposed.current ||
          latest.current.sessionId !== sessionId ||
          latest.current.target !== target ||
          phase.kind !== 'committing' ||
          phase.interactionId !== interactionId
        );
      };
      if (stale()) return;
      const settle = (ok: boolean, nextCanonical: number) =>
        dispatchRef.current({ type: 'commitSettled', interactionId, ok, nextCanonical });
      const committedValue = machine.current.phase.canonical;

      if (commitValue) {
        if (next === committedValue) return settle(true, next);
        const succeeded = await commitValue(next);
        if (stale()) return;
        return settle(succeeded, succeeded ? next : machine.current.phase.canonical);
      }
      if (!submitValue) return settle(true, next);

      const before = selectCanonical(store.getState().mirror);
      let baseline = committedValue;
      if (read) {
        const current = before?.session.sessionId === sessionId ? read(before) : undefined;
        if (current === undefined) return settle(false, committedValue);
        baseline = current;
      } else if (before && before.session.sessionId !== sessionId) {
        return settle(false, committedValue);
      }
      if (next === baseline) return settle(true, baseline);

      const result = await sessionCommit(submitValue(next), { onError });
      if (stale()) return;
      const after = selectCanonical(store.getState().mirror);
      if (
        !after ||
        after.session.sessionId !== sessionId ||
        (before && after.projectId !== before.projectId) ||
        (result && after.projectId !== result.canonical.projectId)
      )
        return settle(false, baseline);
      const current = latest.current.read?.(after);
      // The target is gone, so there is nothing left to restore.
      if (latest.current.read && current === undefined) return settle(true, baseline);
      const nextCanonical = current ?? (result ? latest.current.value : baseline);
      return settle(!!result && result.projection.state !== 'failed', nextCanonical);
    },
    [sessionCommit, store],
  );

  const dispatch = useCallback(
    (event: PreviewEvent): Promise<void> => {
      const { nextState, effects } = reducePreview(machine.current, event);
      machine.current = nextState;
      if (!disposed.current) setValue(previewValue(nextState));
      let submitted = Promise.resolve();
      const run = (effect: PreviewEffect) => {
        if (effect.type === 'submitCommit') {
          submitted = submit(effect.value, effect.interactionId);
          return;
        }
        window.clearTimeout(timer.current);
        if (effect.type === 'schedulePreview')
          timer.current = window.setTimeout(
            () => void send(effect.value, effect.version, false),
            40,
          );
        else if (effect.type === 'flushPreview') void send(effect.value, effect.version, false);
        else
          void send(effect.value, effect.version, true).then(() =>
            dispatchRef.current({ type: 'previewRestored', version: effect.version }),
          );
      };
      effects.forEach(run);
      return submitted;
    },
    [send, submit],
  );
  dispatchRef.current = dispatch;

  useEffect(() => {
    if (scope.current.sessionId === options.sessionId && scope.current.target === options.target)
      return;
    void dispatch({ type: 'scopeChanged', value: latest.current.value });
    scope.current = {
      sessionId: options.sessionId,
      target: options.target,
      preview: latest.current.preview,
    };
  }, [dispatch, options.sessionId, options.target]);

  useEffect(() => {
    void dispatch({ type: 'canonicalUpdated', value: options.value });
  }, [dispatch, options.value]);

  useEffect(() => {
    void dispatch({ type: 'disabledChanged', disabled: !!options.disabled });
  }, [dispatch, options.disabled]);

  useEffect(() => {
    void dispatch({ type: 'auditionChanged', active: auditioning });
  }, [dispatch, auditioning]);

  useEffect(() => {
    disposed.current = false;
    return () => {
      disposed.current = true;
      void dispatchRef.current({ type: 'unmount' });
    };
  }, []);

  const begin = useCallback(() => void dispatch({ type: 'begin' }), [dispatch]);
  const change = useCallback(
    (next: number) => void dispatch({ type: 'change', value: next }),
    [dispatch],
  );
  const commit = useCallback(
    (next: number) => dispatch({ type: 'commit', value: next }),
    [dispatch],
  );
  const cancel = useCallback(() => void dispatch({ type: 'cancel' }), [dispatch]);

  return { value, begin, change, commit, cancel };
}
