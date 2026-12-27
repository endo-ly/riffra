import { TestSessionProvider } from '@/test/support/session-provider';
import { createFakeNativeApi } from '@/test/support/fake-native-api';
// @vitest-environment jsdom

import '@testing-library/jest-dom/vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PluginPicker } from '@/shared/ui/devices/PluginPicker';
import { NATIVE_EFFECTS } from '@/model/native-effects';

afterEach(cleanup);

const instruments = [
  {
    id: 'builtin:01-clean-sub-bass',
    name: 'Clean Sub Bass',
    description: 'A focused low-frequency bass instrument.',
    origin: 'builtIn' as const,
  },
  {
    id: 'user:01a0b3d5-b173-7ac1-a7e4-686e99599f94',
    name: 'User Piano',
    description: 'A user instrument.',
    origin: 'user' as const,
  },
];

const plugins = [
  {
    id: 'plugin:keys',
    name: 'External Keys',
    vendor: 'Example Vendor',
    version: null,
    identifier: null,
    format: 'VST3' as const,
    role: 'instrument' as const,
    path: 'C:\\Plugins\\ExternalKeys.vst3',
    bundle: true,
    modifiedAtMs: null,
    scanState: 'validated' as const,
    realtimeWarmUpSeconds: null,
    playsOwnScore: false,
  },
  {
    id: 'plugin:reverb',
    name: 'External Reverb',
    vendor: 'Example Vendor',
    version: null,
    identifier: null,
    format: 'VST3' as const,
    role: 'effect' as const,
    path: 'C:\\Plugins\\ExternalReverb.vst3',
    bundle: true,
    modifiedAtMs: null,
    scanState: 'validated' as const,
    realtimeWarmUpSeconds: null,
    playsOwnScore: false,
  },
];

describe('PluginPicker', () => {
  it('lists native effects ahead of the VST3 effects they are added beside', () => {
    const onSelectNativeEffect = vi.fn();
    const onSelectPlugin = vi.fn();
    render(
      <TestSessionProvider api={createFakeNativeApi()}>
        <PluginPicker
          title="Add Effect"
          role="effect"
          plugins={plugins}
          nativeEffects={NATIVE_EFFECTS}
          onSelectNativeEffect={onSelectNativeEffect}
          onSelectPlugin={onSelectPlugin}
          onClose={vi.fn()}
        />
      </TestSessionProvider>,
    );

    const nativeHeading = screen.getByText('Native Effects');
    const vst3Heading = screen.getByText('VST3 Effects');
    expect(nativeHeading).toBeInTheDocument();
    expect(vst3Heading).toBeInTheDocument();
    expect(
      nativeHeading.compareDocumentPosition(vst3Heading) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(screen.queryByText('Instruments')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Compressor — Native effect' }));
    expect(onSelectNativeEffect).toHaveBeenCalledWith({ kind: 'compressor', mode: 'clean' });
    fireEvent.click(screen.getByRole('button', { name: 'External Reverb — Example Vendor' }));
    expect(onSelectPlugin).toHaveBeenCalledWith(plugins[1]);
    expect(onSelectNativeEffect).toHaveBeenCalledTimes(1);
  });

  it('omits VST3 plug-ins when the client cannot load them', () => {
    const onSelectNativeEffect = vi.fn();
    render(
      <TestSessionProvider api={createFakeNativeApi()}>
        <PluginPicker
          title="Add Effect"
          role="effect"
          plugins={plugins}
          allowPlugins={false}
          nativeEffects={NATIVE_EFFECTS}
          onSelectNativeEffect={onSelectNativeEffect}
          onSelectPlugin={vi.fn()}
          onClose={vi.fn()}
        />
      </TestSessionProvider>,
    );

    expect(screen.queryByText('VST3 Effects')).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: 'External Reverb — Example Vendor' }),
    ).not.toBeInTheDocument();
    expect(screen.getByPlaceholderText('Search native effects...')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Compressor — Native effect' }));
    expect(onSelectNativeEffect).toHaveBeenCalledWith({ kind: 'compressor', mode: 'clean' });
  });

  it('offers every native effect with its default mode', () => {
    const onSelectNativeEffect = vi.fn();
    render(
      <TestSessionProvider api={createFakeNativeApi()}>
        <PluginPicker
          title="Add Effect"
          role="effect"
          plugins={[]}
          nativeEffects={NATIVE_EFFECTS}
          onSelectNativeEffect={onSelectNativeEffect}
          onSelectPlugin={vi.fn()}
          onClose={vi.fn()}
        />
      </TestSessionProvider>,
    );

    expect(screen.getAllByRole('button', { name: /— Native effect$/ })).toHaveLength(
      NATIVE_EFFECTS.length,
    );
    fireEvent.click(screen.getByRole('button', { name: 'Clipper — Native effect' }));
    expect(onSelectNativeEffect).toHaveBeenLastCalledWith({ kind: 'clipper' });
    fireEvent.click(screen.getByRole('button', { name: 'Saturator — Native effect' }));
    expect(onSelectNativeEffect).toHaveBeenLastCalledWith({ kind: 'saturator', mode: 'tape' });
    fireEvent.click(screen.getByRole('button', { name: 'Reverb — Native effect' }));
    expect(onSelectNativeEffect).toHaveBeenLastCalledWith({ kind: 'reverb', mode: 'plate' });
  });

  it('routes library and external instrument selections to their distinct callbacks', () => {
    const onSelectInstrument = vi.fn();
    const onSelectPlugin = vi.fn();
    render(
      <TestSessionProvider api={createFakeNativeApi()}>
        <PluginPicker
          title="Choose Instrument"
          role="instrument"
          plugins={plugins}
          instruments={instruments}
          onSelectInstrument={onSelectInstrument}
          onSelectPlugin={onSelectPlugin}
          onClose={vi.fn()}
        />
      </TestSessionProvider>,
    );

    fireEvent.click(
      screen.getByRole('button', {
        name: 'Clean Sub Bass — A focused low-frequency bass instrument.',
      }),
    );
    expect(onSelectInstrument).toHaveBeenCalledWith('builtin:01-clean-sub-bass');

    fireEvent.click(screen.getByRole('button', { name: 'User Piano — A user instrument.' }));
    expect(onSelectInstrument).toHaveBeenCalledWith(instruments[1]!.id);

    fireEvent.click(screen.getByRole('button', { name: 'External Keys — Example Vendor' }));
    expect(onSelectPlugin).toHaveBeenCalledWith(plugins[0]);
    expect(screen.queryByRole('button', { name: 'External Reverb — Example Vendor' })).toBeNull();
  });

  it('filters plug-ins by name or vendor and omits instrument sections for effect selection', () => {
    const onSelectPlugin = vi.fn();
    render(
      <TestSessionProvider api={createFakeNativeApi()}>
        <PluginPicker
          title="Add Effect"
          role="effect"
          plugins={plugins}
          onSelectPlugin={onSelectPlugin}
          onClose={vi.fn()}
        />
      </TestSessionProvider>,
    );

    expect(screen.queryByText('Instruments')).not.toBeInTheDocument();
    expect(screen.queryByText('External Instruments')).not.toBeInTheDocument();
    fireEvent.change(screen.getByPlaceholderText('Search plugins...'), {
      target: { value: 'example vendor' },
    });
    const reverb = screen.getByRole('button', { name: 'External Reverb — Example Vendor' });
    fireEvent.click(reverb);

    expect(onSelectPlugin).toHaveBeenCalledWith(plugins[1]);
    expect(screen.queryByRole('button', { name: 'External Keys — Example Vendor' })).toBeNull();
  });
});
