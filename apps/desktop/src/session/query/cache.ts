import { HostConnectionChangedError } from '@/native/invoke';
import { errorText } from '@/shared/errors';
import type { HostMirrorState, HostScope, ProjectScope } from '../mirror/types';

export interface QueryRequest<T> {
  readonly key: string;
  /** The values the result depends on; a change reads it again. */
  readonly inputs: readonly unknown[];
  readonly load: () => Promise<T>;
}

export interface QueryDefinition<T> extends QueryRequest<T> {
  /** Host results survive Project switches; Project results are dropped with their Project. */
  readonly scope: 'host' | 'project';
  onLoaded?(previous: T | null, next: T): void;
  onError?(error: unknown): void;
}

export interface QueryState<T> {
  readonly data: T | null;
  readonly error: string | null;
  /** The inputs `data` and `error` belong to; `null` before the first result. */
  readonly inputs: readonly unknown[] | null;
}

interface QueryEntry {
  state: QueryState<unknown>;
  pending: { readonly inputs: readonly unknown[]; readonly promise: Promise<unknown> } | null;
  stale: boolean;
  readonly listeners: Set<() => void>;
}

type Scopes = Pick<HostMirrorState, 'hostScope' | 'projectScope'>;

const EMPTY: QueryState<never> = { data: null, error: null, inputs: null };

export function equalInputs(left: readonly unknown[], right: readonly unknown[]): boolean {
  return (
    left.length === right.length && left.every((input, index) => Object.is(input, right[index]))
  );
}

/** Results of on-demand Host reads, held for as long as their scope. */
export class QueryCache {
  private readonly hostCache = new WeakMap<HostScope, Map<string, QueryEntry>>();
  private readonly projectCache = new WeakMap<ProjectScope, Map<string, QueryEntry>>();

  private entry(scopes: Scopes, definition: QueryDefinition<unknown>): QueryEntry {
    let entries =
      definition.scope === 'host'
        ? this.hostCache.get(scopes.hostScope)
        : this.projectCache.get(scopes.projectScope);
    if (!entries) {
      entries = new Map();
      if (definition.scope === 'host') this.hostCache.set(scopes.hostScope, entries);
      else this.projectCache.set(scopes.projectScope, entries);
    }
    let entry = entries.get(definition.key);
    if (!entry) {
      entry = { state: EMPTY, pending: null, stale: false, listeners: new Set() };
      entries.set(definition.key, entry);
    }
    return entry;
  }

  state<T>(scopes: Scopes, definition: QueryDefinition<T>): QueryState<T> {
    return this.entry(scopes, definition).state as QueryState<T>;
  }

  subscribe<T>(scopes: Scopes, definition: QueryDefinition<T>, listener: () => void): () => void {
    const { listeners } = this.entry(scopes, definition);
    listeners.add(listener);
    return () => listeners.delete(listener);
  }

  /** Reads unless the result for these inputs is held or on its way. */
  ensure<T>(scopes: Scopes, definition: QueryDefinition<T>): void {
    const entry = this.entry(scopes, definition);
    const { inputs } = entry.state;
    if (!entry.stale && !entry.pending && inputs && equalInputs(inputs, definition.inputs)) return;
    void this.refresh(scopes, definition);
  }

  /** Reads again, sharing a read of the same inputs that is already on its way. */
  refresh<T>(scopes: Scopes, definition: QueryDefinition<T>): Promise<T> {
    const { pending } = this.entry(scopes, definition);
    return pending && equalInputs(pending.inputs, definition.inputs)
      ? (pending.promise as Promise<T>)
      : this.fetch(scopes, definition);
  }

  /** Reads again, superseding any read already on its way. */
  fetch<T>(scopes: Scopes, definition: QueryDefinition<T>): Promise<T> {
    const entry = this.entry(scopes, definition);
    const { inputs } = definition;
    let promise: Promise<T>;
    try {
      promise = Promise.resolve(definition.load());
    } catch (error) {
      promise = Promise.reject(error);
    }
    const pending = { inputs, promise };
    entry.pending = pending;
    entry.stale = false;
    void promise.then(
      (data) => {
        if (entry.pending !== pending) return;
        entry.pending = null;
        const previous = entry.state.data as T | null;
        this.publish(entry, { data, error: null, inputs });
        definition.onLoaded?.(previous, data);
      },
      (error: unknown) => {
        if (entry.pending !== pending) return;
        entry.pending = null;
        if (error instanceof HostConnectionChangedError) {
          entry.stale = true;
          return;
        }
        definition.onError?.(error);
        const held = entry.state.inputs && equalInputs(entry.state.inputs, inputs);
        this.publish(entry, {
          data: held ? entry.state.data : null,
          error: errorText(error),
          inputs,
        });
      },
    );
    return promise;
  }

  /** Marks a result outdated and reads it again if something shows it. */
  invalidate<T>(scopes: Scopes, definition: QueryDefinition<T>): void {
    const entry = this.entry(scopes, definition);
    entry.pending = null;
    entry.stale = true;
    if (entry.listeners.size > 0) void this.fetch(scopes, definition);
  }

  /** Edits a held result locally. */
  update<T>(scopes: Scopes, definition: QueryDefinition<T>, edit: (data: T) => T): void {
    const entry = this.entry(scopes, definition);
    if (entry.state.data === null) return;
    this.publish(entry, { ...entry.state, data: edit(entry.state.data as T) });
  }

  private publish(entry: QueryEntry, state: QueryState<unknown>): void {
    entry.state = state;
    for (const listener of entry.listeners) listener();
  }
}
