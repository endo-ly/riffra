import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from '@/shared/ui/Icon';
import { pushOverlay } from '@/shared/ui/overlayStack';
import { ThemePicker } from './ThemePicker';
import styles from './ThemeMenu.module.css';

/** The top bar button that opens the theme choice over the Showcase, which stays in view. */
export function ThemeMenu() {
  const [anchor, setAnchor] = useState<{ left: number; top: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const open = anchor !== null;

  useEffect(() => {
    if (!open) return;
    const close = () => {
      if (panelRef.current?.contains(document.activeElement)) triggerRef.current?.focus();
      setAnchor(null);
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      if (triggerRef.current?.contains(target) || panelRef.current?.contains(target)) return;
      close();
    };
    const removeOverlay = pushOverlay({ close, closeDisabled: () => false });
    // Captured, so surfaces that cancel the pointer's default still dismiss the panel.
    window.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('resize', close);
    return () => {
      removeOverlay();
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('resize', close);
    };
  }, [open]);

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label="Theme"
        title="Showcase theme"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={(event) => {
          const { left, bottom } = event.currentTarget.getBoundingClientRect();
          setAnchor((current) => (current ? null : { left, top: bottom }));
        }}
      >
        <Icon name="theme" />
      </button>
      {anchor &&
        createPortal(
          <div
            ref={panelRef}
            className={styles.panel}
            role="dialog"
            aria-label="Showcase theme"
            style={
              {
                '--anchor-left': `${anchor.left}px`,
                '--anchor-top': `${anchor.top}px`,
              } as CSSProperties
            }
          >
            <ThemePicker />
          </div>,
          document.body,
        )}
    </>
  );
}
