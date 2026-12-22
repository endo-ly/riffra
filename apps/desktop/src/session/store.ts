import { createStore, type StoreApi } from 'zustand/vanilla';
import { subscribeWithSelector } from 'zustand/middleware';
import type { Mutate } from 'zustand/vanilla';
import { disconnectedMirrorState } from './mirror/initial';
import { reduceHostMirror } from './mirror/reducer';
import type { HostMirrorEvent, HostMirrorState } from './mirror/types';
import type { UpdateView } from './view/actions';
import { reconcileView } from './view/reconcile';
import { initialViewState, type ViewState } from './view/types';

interface SessionState {
  readonly mirror: HostMirrorState;
  readonly view: ViewState;
}

export type SessionStore = Mutate<
  StoreApi<SessionState>,
  [['zustand/subscribeWithSelector', never]]
> & {
  dispatchHostEvent(event: HostMirrorEvent): void;
  updateView: UpdateView;
};

export function createSessionStore(): SessionStore {
  const store = createStore<SessionState>()(
    subscribeWithSelector(() => ({
      mirror: disconnectedMirrorState(),
      view: initialViewState(),
    })),
  );
  return Object.assign(store, {
    dispatchHostEvent(event: HostMirrorEvent) {
      store.setState((state) => {
        const mirror = reduceHostMirror(state.mirror, event);
        if (mirror === state.mirror) return state;
        return { mirror, view: reconcileView(state.view, state.mirror, mirror) };
      });
    },
    updateView(recipe: Parameters<UpdateView>[0]) {
      store.setState((state) => {
        const view = recipe(state.view, state.mirror);
        return view === state.view ? state : { view };
      });
    },
  });
}
