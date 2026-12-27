import { useCallback, useLayoutEffect, useRef, type PointerEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { Icon } from './Icon';
import styles from './Sheet.module.css';
import { useModalOverlay } from './useModalOverlay';

const DRAG_START_PX = 6;
const CLOSE_DISTANCE_PX = 96;
const CLOSE_SPEED_PX_PER_MS = 0.5;
/** Matches the closing transition of the surface. */
const CLOSE_DURATION_MS = 180;

interface Drag {
  readonly pointerId: number;
  readonly startY: number;
  y: number;
  at: number;
  /** Pixels per ms, positive while moving down. */
  speed: number;
}

interface SheetProps {
  title: string;
  /** Whether the title is drawn above the content; it names the sheet either way. */
  titleShown?: boolean;
  /** Whether the screen behind is dimmed; off when the choice is judged by looking at it. */
  dimmed?: boolean;
  /** Returns to the sheet this one was opened from. */
  onBack?: () => void;
  onClose: () => void;
  children: ReactNode;
}

/**
 * A surface over the phone screen that pressing outside closes. Upright, it
 * rises from the bottom edge and can be pulled down; on its side, it is a
 * popover under the top bar. The style sheet alone decides between the two.
 */
export function Sheet({
  title,
  titleShown = true,
  dimmed = true,
  onBack,
  onClose,
  children,
}: SheetProps) {
  const surfaceRef = useRef<HTMLElement>(null);
  const grabberRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const closing = useRef<number | undefined>(undefined);
  const drag = useRef<Drag | null>(null);
  const dragged = useRef(false);

  const pullTo = (offset: number | null) => {
    if (surfaceRef.current)
      surfaceRef.current.style.transform = offset === null ? '' : `translateY(${offset}px)`;
  };
  const close = () => {
    if (closing.current !== undefined) return;
    pullTo(null);
    surfaceRef.current?.setAttribute('data-closing', '');
    closing.current = window.setTimeout(onClose, CLOSE_DURATION_MS);
  };
  useModalOverlay(close);
  useLayoutEffect(() => () => window.clearTimeout(closing.current), []);

  // A body that fits is pulled like the rest of the sheet; a longer one scrolls.
  const updateScrollable = useCallback(() => {
    const body = bodyRef.current;
    if (body) body.toggleAttribute('data-scrollable', body.scrollHeight > body.clientHeight);
  }, []);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body) return;
    updateScrollable();
    const observer = new ResizeObserver(updateScrollable);
    observer.observe(body);
    return () => observer.disconnect();
  }, [updateScrollable]);
  useLayoutEffect(() => {
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
    updateScrollable();
  }, [title, updateScrollable]);

  const onPointerDown = (event: PointerEvent<HTMLElement>) => {
    dragged.current = false;
    const body = bodyRef.current;
    if (!event.isPrimary || closing.current !== undefined) return;
    // The sheet is pulled only where it is drawn with a grabber.
    if (!grabberRef.current?.offsetHeight) return;
    if (body?.hasAttribute('data-scrollable') && body.contains(event.target as Node)) return;
    drag.current = {
      pointerId: event.pointerId,
      startY: event.clientY,
      y: event.clientY,
      at: event.timeStamp,
      speed: 0,
    };
  };
  const onPointerMove = (event: PointerEvent<HTMLElement>) => {
    const current = drag.current;
    if (current?.pointerId !== event.pointerId) return;
    const offset = event.clientY - current.startY;
    if (!dragged.current) {
      if (Math.abs(offset) < DRAG_START_PX) return;
      // Captured only now, so a press that stays put still reaches the control under it.
      event.currentTarget.setPointerCapture(event.pointerId);
      event.currentTarget.setAttribute('data-dragging', '');
      dragged.current = true;
    }
    current.speed = (event.clientY - current.y) / Math.max(1, event.timeStamp - current.at);
    current.y = event.clientY;
    current.at = event.timeStamp;
    pullTo(Math.max(0, offset));
  };
  const endDrag = (event: PointerEvent<HTMLElement>) => {
    const current = drag.current;
    if (current?.pointerId !== event.pointerId) return;
    drag.current = null;
    if (!dragged.current) return;
    event.currentTarget.removeAttribute('data-dragging');
    const pulledAway =
      event.type === 'pointerup' &&
      (current.y - current.startY > CLOSE_DISTANCE_PX || current.speed > CLOSE_SPEED_PX_PER_MS);
    if (pulledAway) close();
    else pullTo(null);
  };

  return createPortal(
    <div
      className={styles.backdrop}
      data-dimmed={dimmed || undefined}
      role="presentation"
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <section
        ref={surfaceRef}
        className={styles.sheet}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onClickCapture={(event) => {
          if (!dragged.current) return;
          dragged.current = false;
          event.stopPropagation();
        }}
      >
        <div ref={grabberRef} className={styles.grabber} aria-hidden="true" />
        {titleShown && (
          <header className={styles.header}>
            {onBack && (
              <button type="button" className={styles.back} aria-label="Back" onClick={onBack}>
                <Icon name="chevron" />
              </button>
            )}
            <h2>{title}</h2>
          </header>
        )}
        <div ref={bodyRef} className={styles.body}>
          {children}
        </div>
      </section>
    </div>,
    document.body,
  );
}
