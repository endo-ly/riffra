import { QRCodeSVG } from 'qrcode.react';
import { selectHostReady, useAtComputer, useMirror, useSessionActions } from '@/session';
import { notify } from '@/shared/notify';
import controls from '@/shared/ui/controls.module.css';
import { InlineMessage } from '@/shared/ui/message/InlineMessage';
import styles from './BrowserAccess.module.css';

async function copyUrl(url: string) {
  try {
    await navigator.clipboard.writeText(url);
    notify.info('Browser access URL copied');
  } catch (error) {
    notify.error('Browser access URL could not be copied', { cause: error });
  }
}

function PortField({ port }: { port: number }) {
  const { setPort } = useSessionActions().browserAccess;
  const commit = async (input: HTMLInputElement) => {
    const next = Number(input.value);
    if (next === port) return;
    const valid = Number.isInteger(next) && next >= 1 && next <= 65535;
    if (!valid || !(await setPort(next))) input.value = String(port);
  };
  return (
    <label className={styles.portRow}>
      Port
      <input
        key={port}
        type="number"
        min={1}
        max={65535}
        className={styles.portInput}
        defaultValue={port}
        onBlur={(event) => void commit(event.currentTarget)}
        onKeyDown={(event) => {
          if (event.key === 'Escape') event.currentTarget.value = String(port);
          if (event.key === 'Enter' || event.key === 'Escape') event.currentTarget.blur();
        }}
      />
    </label>
  );
}

export function BrowserAccess() {
  const atComputer = useAtComputer();
  const { access, port } = useMirror((mirror) => mirror.browserAccess);
  const hostConnected = useMirror(selectHostReady);
  const { start, stop } = useSessionActions().browserAccess;

  if (!atComputer) return null;

  const checked = access.mode === 'on' || access.mode === 'starting';
  const disabled =
    access.mode === 'starting' ||
    access.mode === 'stopping' ||
    (!hostConnected && (access.mode === 'off' || access.mode === 'failed'));
  return (
    <section className={styles.browserAccess} aria-label="Browser access">
      <div className={styles.header}>
        <span className={styles.label}>Browser access</span>
        <input
          type="checkbox"
          role="switch"
          className={controls.switch}
          aria-label="Browser access"
          checked={checked}
          disabled={disabled}
          onChange={() => void (access.mode === 'on' ? stop() : start())}
        />
      </div>
      {(access.mode === 'off' || access.mode === 'failed') && <PortField port={port} />}
      {access.mode === 'starting' && <p className={styles.status}>Starting…</p>}
      {access.mode === 'stopping' && <p className={styles.status}>Stopping…</p>}
      {access.mode === 'failed' && <InlineMessage tone="danger">{access.reason}</InlineMessage>}
      {access.mode === 'on' && (
        <>
          <div className={styles.urlRow}>
            <span className={styles.url}>{access.url}</span>
            <button
              type="button"
              className={controls.smallButton}
              onClick={() => void copyUrl(access.url)}
            >
              Copy
            </button>
          </div>
          <div className={styles.published}>
            <QRCodeSVG
              value={access.url}
              marginSize={4}
              bgColor="#ffffff"
              fgColor="#000000"
              title="Browser access QR code"
            />
            <span className={styles.login}>Signed in as {access.login}</span>
          </div>
          <p className={styles.trayNote}>Keeps running in the tray after you close the window.</p>
        </>
      )}
    </section>
  );
}
