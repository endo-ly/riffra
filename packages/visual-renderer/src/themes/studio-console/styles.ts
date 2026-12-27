import { STUDIO_CONSOLE_FONT_FACES } from './fonts';
import { TOKENS } from './tokens';

const P = TOKENS;

/** The color mode menu's chevron, drawn in the control's chevron color. */
const CHEVRON = `url("data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 6'><path d='M1 1l4 4 4-4' fill='none' stroke='${P.control.chevron}' stroke-width='1.4'/></svg>`,
)}")`;

/**
 * Self-contained scoped stylesheet for the Studio Console theme.
 *
 * The theme is one continuous surface split by hairlines: the timeline canvas
 * on the left and a narrow side column on the right. Every rule is scoped
 * under `.sc-root` with explicit sizes, so host page styles cannot reshape it.
 *
 * Intentionally contains no CSS transitions or keyframe animations so every
 * rendered frame is a pure function of `(snapshot, timeSec, state)`.
 */
export const STUDIO_CONSOLE_STYLES = `${STUDIO_CONSOLE_FONT_FACES}
.sc-root {
  box-sizing: border-box;
  width: 100%;
  height: 100%;
  min-height: 0;
  display: flex;
  flex-direction: column;
  container: sc-root / size;
  background: ${P.surface.base};
  color: ${P.text.primary};
  font-family: ${P.typography.sans};
  user-select: none;
  overflow: hidden;
}

.sc-root *,
.sc-root *::before,
.sc-root *::after {
  box-sizing: border-box;
}

/*
 * Everything the theme draws sits in the frame. A vertical video keeps the top
 * 168px of a 1080 x 1920 screen clear for the status bar. The timeline may run
 * under the platform's bottom overlay, since below that band only notes and
 * rhythm dots are drawn.
 */
.sc-root .sc-frame {
  flex: 1 1 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

/* Main: timeline + side column */
.sc-root .sc-main {
  flex: 1 1 0;
  min-height: 0;
  display: grid;
  grid-template-columns: minmax(0, 1fr) clamp(260px, 22%, 420px);
}

.sc-root .sc-piano-panel {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
}

.sc-root .sc-piano-canvas-wrap {
  position: relative;
  flex: 1 1 0;
  min-height: 120px;
}

.sc-root .sc-piano-canvas {
  display: block;
  width: 100%;
  height: 100%;
}

.sc-root .sc-piano-canvas[data-seekable="true"] {
  cursor: pointer;
}

/* Side column: key, Circle of Fifths, color key */
.sc-root .sc-side {
  display: flex;
  flex-direction: column;
  gap: 20px;
  min-height: 0;
  padding: 24px 20px;
  border-left: 1px solid ${P.line.panel};
  overflow-y: auto;
  scrollbar-width: thin;
  scrollbar-color: ${P.control.border} transparent;
}

.sc-root:not([data-layout="9:16"]) .sc-side {
  container-type: size;
}

/* Key */
.sc-root .sc-key {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
}

.sc-root .sc-key[hidden] {
  display: none;
}

.sc-root .sc-key-name {
  display: flex;
  align-items: baseline;
  gap: 8px;
}

.sc-root .sc-key-tonic {
  font-size: 34px;
  font-weight: 700;
  line-height: 1;
  color: ${P.text.primary};
}

.sc-root .sc-key-scale {
  font-size: 15px;
  font-weight: 500;
  color: ${P.text.secondary};
}

.sc-root:not([data-layout="9:16"]) .sc-key-tonic {
  font-size: clamp(28px, 12cqw, 44px);
}

/* Circle of Fifths */
.sc-root .sc-circle {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 16px;
  flex-shrink: 0;
}

.sc-root .sc-circle-svg {
  display: block;
  overflow: visible;
}

/*
 * Beside the timeline the side column is a size container: the circle fills
 * its width but leaves room below for the color key on short windows.
 */
.sc-root:not([data-layout="9:16"]) .sc-circle-svg {
  width: min(100cqw, 52cqh);
  height: auto;
  aspect-ratio: 1;
}

/* Color key */
.sc-root .sc-color-key {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
  padding-top: 20px;
  border-top: 1px solid ${P.line.panel};
}

.sc-root .sc-color-mode {
  appearance: none;
  align-self: flex-start;
  height: 26px;
  margin: 0;
  padding: 0 28px 0 10px;
  border: 1px solid ${P.control.border};
  border-radius: 6px;
  background: ${CHEVRON} no-repeat right 10px center / 9px 6px, ${P.control.surface};
  color: ${P.control.text};
  color-scheme: dark;
  font-family: ${P.typography.sans};
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
}

.sc-root .sc-color-mode:hover {
  border-color: ${P.control.borderHover};
}

.sc-root .sc-color-mode[hidden] {
  display: none;
}

.sc-root .sc-legend {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.sc-root .sc-legend-item {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  font-size: 12px;
  line-height: 16px;
  color: ${P.text.secondary};
}

.sc-root .sc-legend-item[hidden] {
  display: none;
}

.sc-root .sc-legend-item span:last-child {
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.sc-root .sc-legend-swatch {
  width: 8px;
  height: 8px;
  border-radius: 2px;
  flex-shrink: 0;
}

/*
 * A short free frame, such as a phone on its side, has no height to stack the
 * side column: the key and the Circle of Fifths stand side by side, without the
 * color key.
 */
@container sc-root (height < 420px) {
  .sc-root[data-layout="free"] .sc-main {
    grid-template-columns: minmax(0, 1fr) clamp(260px, 36%, 340px);
  }

  .sc-root[data-layout="free"] .sc-side {
    flex-direction: row;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 12px;
    overflow: hidden;
  }

  .sc-root[data-layout="free"] .sc-key {
    flex: 1 1 0;
    min-width: 0;
  }

  .sc-root[data-layout="free"] .sc-key-name {
    flex-direction: column;
    align-items: center;
    gap: 4px;
    text-align: center;
  }

  .sc-root[data-layout="free"] .sc-key-scale {
    font-size: clamp(10px, 4.6cqw, 15px);
  }

  .sc-root[data-layout="free"] .sc-circle-svg {
    width: min(56cqw, 100cqh);
  }

  .sc-root[data-layout="free"] .sc-color-key {
    display: none;
  }
}

/* Too narrow for the pair beside the timeline: the key returns above the circle. */
@container sc-root (height < 420px) and (width < 520px) {
  .sc-root[data-layout="free"] .sc-main {
    grid-template-columns: minmax(0, 1fr) 128px;
  }

  .sc-root[data-layout="free"] .sc-side {
    flex-direction: column;
    padding: 8px;
  }

  .sc-root[data-layout="free"] .sc-key {
    flex: 0 0 auto;
  }

  .sc-root[data-layout="free"] .sc-key-scale {
    font-size: 12px;
  }

  .sc-root[data-layout="free"] .sc-circle-svg {
    width: min(100cqw, 60cqh);
  }
}

/*
 * 9:16 draws the whole theme at 1.5x so labels read on a phone. The key, the
 * Circle of Fifths, and the color key stand on one centered axis above the
 * timeline. The top 96px and the bottom 240px of 1080 x 1920 stay clear for
 * the status bar and the player's controls.
 */
.sc-root[data-layout="9:16"] {
  zoom: 1.5;
}

.sc-root[data-layout="9:16"] .sc-frame {
  margin-top: 5cqh;
  margin-bottom: 12.5cqh;
}

.sc-root[data-layout="9:16"] .sc-main {
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: auto minmax(0, 1fr);
}

.sc-root[data-layout="9:16"] .sc-piano-panel {
  grid-row: 2;
}

.sc-root[data-layout="9:16"] .sc-side {
  grid-row: 1;
  align-items: center;
  gap: 10px;
  padding: 10px 24px 26px;
  border-left: 0;
  border-bottom: 1px solid ${P.line.panel};
  overflow: hidden;
}

.sc-root[data-layout="9:16"] .sc-key-tonic {
  font-size: 30px;
}

.sc-root[data-layout="9:16"] .sc-circle-svg {
  width: 270px;
  height: 270px;
}

.sc-root[data-layout="9:16"] .sc-color-key {
  width: 100%;
  padding-top: 0;
  border-top: 0;
}

.sc-root[data-layout="9:16"] .sc-legend {
  flex-direction: row;
  flex-wrap: wrap;
  justify-content: center;
  gap: 8px 18px;
}

.sc-root[data-layout="9:16"] .sc-legend-item {
  font-size: 13px;
  line-height: 16px;
  gap: 7px;
}
`;
