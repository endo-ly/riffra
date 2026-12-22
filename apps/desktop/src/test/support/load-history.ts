import { selectCanonical } from '@/session/mirror/selectors';
import { historyListQuery } from '@/session/query/keys';
import type { Session } from '@/session/session-context';

/** Loads the History list the way an open History panel does. */
export async function loadHistory({ api, store, queries }: Session) {
  const { mirror } = store.getState();
  const headNumber = selectCanonical(mirror)!.history.head.number;
  await queries.fetch(mirror, historyListQuery(api, store.updateView, headNumber));
}
