import { matchesInstrumentQuery, matchesPluginQuery } from '@/model/instrument-search';
import type {
  InternalEffectType,
  InstrumentLibraryItem,
  PluginEntry,
  PluginRole,
} from '@/model/generated';
import type { NativeEffectChoice } from '@/model/native-effects';
import { Modal } from '@/shared/ui/Modal';
import { useMemo, useState } from 'react';
import styles from './Picker.module.css';

type PickerInstrument = Pick<InstrumentLibraryItem, 'id' | 'name' | 'description' | 'origin'>;

interface PluginPickerProps {
  title: string;
  role: PluginRole;
  plugins: PluginEntry[];
  /** Whether VST3 plug-ins may be chosen; off where the client cannot load PC files. */
  allowPlugins?: boolean;
  /** Built-in and user instruments listed before the VST3 instruments. */
  instruments?: PickerInstrument[];
  /** Native effects listed before the VST3 effects. */
  nativeEffects?: readonly NativeEffectChoice[];
  onSelectPlugin: (plugin: PluginEntry) => void;
  onSelectInstrument?: (instrumentId: string) => void;
  onSelectNativeEffect?: (effectType: InternalEffectType) => void;
  onClose: () => void;
}

export function PluginPicker(props: PluginPickerProps) {
  const [query, setQuery] = useState('');
  const hasInstruments = props.instruments !== undefined;
  const hasNativeEffects = (props.nativeEffects?.length ?? 0) > 0;
  const allowPlugins = props.allowPlugins ?? true;
  const normalizedQuery = query.trim().toLowerCase();
  const filteredInstruments = useMemo(
    () =>
      (props.instruments ?? []).filter((instrument) => matchesInstrumentQuery(instrument, query)),
    [props.instruments, query],
  );
  const filteredNativeEffects = useMemo(
    () =>
      (props.nativeEffects ?? []).filter(
        (effect) => !normalizedQuery || effect.label.toLowerCase().includes(normalizedQuery),
      ),
    [props.nativeEffects, normalizedQuery],
  );
  const filteredPlugins = useMemo(
    () =>
      allowPlugins
        ? props.plugins.filter(
            (plugin) => plugin.role === props.role && matchesPluginQuery(plugin, query),
          )
        : [],
    [allowPlugins, props.plugins, props.role, query],
  );
  const roleLabel = props.role === 'instrument' ? 'instrument' : 'effect';

  return (
    <Modal
      label={props.title}
      closeOnBackdrop
      onClose={props.onClose}
      className={styles.pluginPicker}
    >
      <header>
        <strong>{props.title}</strong>
        <button type="button" className={styles.pluginPickerCancel} onClick={props.onClose}>
          Cancel
        </button>
      </header>
      <input
        autoFocus
        type="text"
        placeholder={
          hasInstruments
            ? allowPlugins
              ? 'Search instruments and plugins...'
              : 'Search instruments...'
            : hasNativeEffects
              ? allowPlugins
                ? 'Search effects and plugins...'
                : 'Search native effects...'
              : 'Search plugins...'
        }
        value={query}
        onChange={(event) => setQuery(event.currentTarget.value)}
      />
      <div className={styles.pluginPickerList}>
        {hasInstruments && (
          <>
            <strong>Instruments</strong>
            {filteredInstruments.map((instrument) => (
              <button
                key={instrument.id}
                type="button"
                className={styles.pluginPickerItem}
                aria-label={`${instrument.name}${instrument.description ? ` — ${instrument.description}` : ''}`}
                onClick={() => props.onSelectInstrument?.(instrument.id)}
              >
                <span>{instrument.name}</span>
                {instrument.description && <small>{instrument.description}</small>}
              </button>
            ))}
            {!filteredInstruments.length && (
              <p className={styles.pluginPickerEmpty}>No instruments match your search.</p>
            )}
            {allowPlugins && <strong>External Instruments</strong>}
          </>
        )}
        {hasNativeEffects && (
          <>
            <strong>Native Effects</strong>
            {filteredNativeEffects.map((effect) => (
              <button
                key={effect.label}
                type="button"
                className={styles.pluginPickerItem}
                aria-label={`${effect.label} — Native effect`}
                onClick={() => props.onSelectNativeEffect?.(effect.effectType)}
              >
                <span>{effect.label}</span>
                <small>Native</small>
              </button>
            ))}
            {!filteredNativeEffects.length && (
              <p className={styles.pluginPickerEmpty}>No native effects match your search.</p>
            )}
            {allowPlugins && <strong>VST3 Effects</strong>}
          </>
        )}
        {allowPlugins && (
          <>
            {!filteredPlugins.length && (
              <p className={styles.pluginPickerEmpty}>
                {hasInstruments
                  ? query.trim()
                    ? 'No external instruments match your search.'
                    : 'No VST3 instruments found.'
                  : query.trim()
                    ? `No VST3 ${roleLabel}s match your search.`
                    : `No VST3 ${roleLabel}s found.`}
              </p>
            )}
            {filteredPlugins.map((plugin) => (
              <button
                key={plugin.id}
                type="button"
                className={styles.pluginPickerItem}
                aria-label={`${plugin.name} — ${plugin.vendor ?? 'Unknown vendor'}`}
                onClick={() => props.onSelectPlugin(plugin)}
              >
                <span>{plugin.name}</span>
                <small>{plugin.vendor ?? 'Unknown vendor'}</small>
              </button>
            ))}
          </>
        )}
      </div>
    </Modal>
  );
}
