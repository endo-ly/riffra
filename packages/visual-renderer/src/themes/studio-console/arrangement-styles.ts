import type { Arrangement } from './arrangement';
import { TOKENS } from './tokens';

const P = TOKENS;

/** The timeline with the full side column on its right. */
const WIDE = `
.sc-main {
  grid-template-columns: minmax(0, 1fr) clamp(260px, 22%, 420px);
}

/* A size container: the circle fills its width but leaves room for the color key. */
.sc-side {
  container-type: size;
  flex-direction: column;
  gap: 20px;
  padding: 24px 20px;
  border-left: 1px solid ${P.line.panel};
  overflow-y: auto;
  scrollbar-width: thin;
  scrollbar-color: ${P.control.border} transparent;
}

.sc-key-name {
  align-items: baseline;
  gap: 8px;
}

.sc-key-tonic {
  font-size: clamp(28px, 12cqw, 44px);
}

.sc-key-scale {
  font-size: 15px;
}

.sc-circle-svg {
  width: min(100cqw, 52cqh);
}

.sc-color-key {
  display: flex;
  padding-top: 20px;
  border-top: 1px solid ${P.line.panel};
}

.sc-legend {
  flex-direction: column;
  gap: 8px;
}

.sc-legend-item {
  gap: 10px;
  font-size: 12px;
}
`;

/**
 * A low frame, such as a phone on its side. The key stands beside the circle, or
 * above it once the column is too narrow for both.
 */
const SHORT = `
.sc-main {
  grid-template-columns: minmax(0, 1fr) clamp(128px, 36%, 340px);
}

.sc-side {
  container-type: size;
  flex-wrap: wrap;
  align-items: center;
  align-content: center;
  justify-content: center;
  gap: 12px;
  padding: 12px;
  border-left: 1px solid ${P.line.panel};
  overflow: hidden;
}

.sc-key {
  flex: 1 1 76px;
}

.sc-key-name {
  flex-direction: column;
  align-items: center;
  gap: 4px;
  text-align: center;
}

.sc-key-tonic {
  font-size: clamp(28px, 12cqw, 44px);
}

.sc-key-scale {
  font-size: clamp(12px, 4.6cqw, 15px);
}

.sc-circle-svg {
  width: min(max(56cqw, 104px), 100cqh);
}

.sc-color-key {
  display: none;
}
`;

/** An upright phone. The key and the circle share a low band above the timeline. */
const STACKED = `
.sc-main {
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: clamp(136px, 25cqh, 200px) minmax(0, 1fr);
}

.sc-piano-panel {
  grid-row: 2;
}

.sc-side {
  grid-row: 1;
  container-type: size;
  align-items: center;
  justify-content: center;
  gap: 32px;
  padding: 8px 16px;
  border-bottom: 1px solid ${P.line.panel};
  overflow: hidden;
}

.sc-key-name {
  flex-direction: column;
  align-items: center;
  gap: 4px;
  text-align: center;
}

.sc-key-tonic {
  font-size: clamp(28px, 12cqw, 44px);
}

.sc-key-scale {
  font-size: 15px;
}

.sc-circle-svg {
  width: min(50cqw, 100cqh);
}

.sc-color-key {
  display: none;
}
`;

/**
 * The vertical video draws the whole theme at 1.5x so labels read on a phone. The
 * key, the Circle of Fifths, and the color key stand on one centered axis above
 * the timeline. The top 96px and the bottom 240px of 1080 x 1920 stay clear for
 * the status bar and the player's controls.
 */
const VERTICAL = `
& {
  zoom: 1.5;
}

.sc-frame {
  margin-top: 5cqh;
  margin-bottom: 12.5cqh;
}

.sc-main {
  grid-template-columns: minmax(0, 1fr);
  grid-template-rows: auto minmax(0, 1fr);
}

.sc-piano-panel {
  grid-row: 2;
}

.sc-side {
  grid-row: 1;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  padding: 10px 24px 26px;
  border-bottom: 1px solid ${P.line.panel};
  overflow: hidden;
}

.sc-key-name {
  align-items: baseline;
  gap: 8px;
}

.sc-key-tonic {
  font-size: 30px;
}

.sc-key-scale {
  font-size: 15px;
}

.sc-circle-svg {
  width: 270px;
}

.sc-color-key {
  display: flex;
  width: 100%;
}

.sc-legend {
  flex-flow: row wrap;
  justify-content: center;
  gap: 8px 18px;
}

.sc-legend-item {
  gap: 7px;
  font-size: 13px;
}
`;

const STYLES: Record<Arrangement, string> = {
  wide: WIDE,
  short: SHORT,
  stacked: STACKED,
  vertical: VERTICAL,
};

/** One block per arrangement. Only one applies at a time, so none overrides another. */
export const ARRANGEMENT_STYLES = Object.entries(STYLES)
  .map(([arrangement, rules]) => `.sc-root[data-arrangement="${arrangement}"] {${rules}}`)
  .join('\n\n');
