import { ARRANGEMENT_STYLES } from './arrangement-styles';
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
 * The theme is one continuous surface split by hairlines. The rules here hold
 * in every arrangement; what differs between them is in `arrangement-styles.ts`.
 * Every rule is scoped under `.sc-root` with explicit sizes, so host page styles
 * cannot reshape it.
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

/* Everything the theme draws sits in the frame, which can leave parts of the root clear. */
.sc-root .sc-frame {
  flex: 1 1 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.sc-root .sc-main {
  flex: 1 1 0;
  min-height: 0;
  display: grid;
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

/* The side: key, Circle of Fifths, color key */
.sc-root .sc-side {
  display: flex;
  min-height: 0;
}

/* Key */
.sc-root .sc-key[hidden] {
  display: none;
}

.sc-root .sc-key-name {
  display: flex;
  justify-content: center;
}

.sc-root .sc-key-tonic {
  font-weight: 700;
  line-height: 1;
  color: ${P.text.primary};
}

.sc-root .sc-key-scale {
  font-weight: 500;
  color: ${P.text.secondary};
}

/* Circle of Fifths */
.sc-root .sc-circle {
  display: flex;
  flex-direction: column;
  align-items: center;
  flex-shrink: 0;
}

.sc-root .sc-circle-svg {
  display: block;
  height: auto;
  aspect-ratio: 1;
  overflow: visible;
}

/* Color key */
.sc-root .sc-color-key {
  flex-direction: column;
  gap: 12px;
  min-width: 0;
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
  margin: 0;
  padding: 0;
  list-style: none;
}

.sc-root .sc-legend-item {
  display: flex;
  align-items: center;
  min-width: 0;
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

${ARRANGEMENT_STYLES}`;
