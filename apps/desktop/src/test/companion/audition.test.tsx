// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { act, cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { AuditionVersion } from '@/companion/model/audition';
import { CompanionApp } from '@/companion/CompanionApp';
import { selectBoot } from '@/session';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
import { renderWithSession } from '@/test/support/session-provider';
import { installAudioStub } from './audio-stub';

let audio: ReturnType<typeof installAudioStub> | null = null;

beforeEach(() => {
  audio = installAudioStub();
});

afterEach(() => {
  cleanup();
  audio?.restore();
  audio = null;
});

function auditJob(id: number) {
  return {
    kind: 'audition' as const,
    id: `job:audition:${id}`,
    state: 'completed' as const,
    progress: 1,
    message: 'completed',
    result: `/tmp/audition-${id}.wav`,
  };
}

describe('Companion audition files', () => {
  it('renders the head again with Update after the head and sequence advance', async () => {
    // Arrange
    const revisions: AuditionVersion[] = [];
    const api = createFakeNativeApi();
    api.setResponse('renderAudition', (params: { revision: AuditionVersion }) => {
      revisions.push(params.revision);
      return Promise.resolve(auditJob(revisions.length));
    });
    const rendered = renderWithSession(<CompanionApp />, { api });
    const play = await screen.findByRole('button', { name: 'Play' });
    await waitFor(() => expect(play).toBeEnabled());
    expect(
      within(screen.getByLabelText('Version A')).getByRole('option', { name: 'Current (#1)' }),
    ).toBeInTheDocument();
    expect(revisions).toEqual([]);

    // Act
    await userEvent.click(play);
    await waitFor(() => expect(revisions).toEqual(['head']));

    // Assert
    expect(screen.queryByRole('button', { name: 'Update' })).not.toBeInTheDocument();
    const boot = selectBoot(rendered.session.store.getState().mirror)!.canonical;
    act(() =>
      rendered.session.store.dispatchHostEvent({
        type: 'canonicalChanged',
        canonical: {
          ...boot,
          sequence: boot.sequence + 1,
          history: {
            ...boot.history,
            head: { ...boot.history.head, number: boot.history.head.number + 1 },
          },
        },
      }),
    );
    const update = await screen.findByRole('button', { name: 'Update' });
    expect(
      within(screen.getByLabelText('Version A')).getByRole('option', { name: 'Current (#2)' }),
    ).toBeInTheDocument();

    // Act
    await userEvent.click(update);

    // Assert
    await waitFor(() => expect(revisions).toEqual(['head', 'head']));
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: 'Update' })).not.toBeInTheDocument(),
    );
  });
});
