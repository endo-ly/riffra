import type { ChordRole, TrackCategory } from '../../generated';
import type { Arrangement } from './arrangement';

/**
 * Design tokens of the Studio Console theme, the one place its look is tuned.
 *
 * Tokens come in three tiers, and each tier reads only the ones above it:
 *
 * 1. Hues: the raw colors, private to this file.
 * 2. Foundation: surfaces, text, lines, accents, and the colors of notes and
 *    hits, named by role and shared by every part of the theme.
 * 3. Components: the recipes of one part, such as the timeline or the Circle
 *    of Fifths, including its geometry and motion.
 *
 * Canvas, SVG, and `styles.ts` read colors only from here. A component recipe
 * names a foundation token when it means the same role, so a role changes in
 * one place.
 */

type Rgb = readonly [number, number, number];

/** The fill, border, glow, and bright core of a block that lights up on the timeline. */
export interface GlowColor {
  readonly fill: string;
  readonly stroke: string;
  readonly glow: string;
  readonly core: string;
}

// Tier 1: hues.

const WHITE: Rgb = [255, 255, 255];
/** Cool blue-gray that tints hairlines and quiet fills over the dark surfaces. */
const INK: Rgb = [182, 204, 240];
const AMBER: Rgb = [245, 185, 99];
const AMBER_BRIGHT: Rgb = [255, 220, 158];
const CYAN: Rgb = [76, 215, 232];
const VIOLET: Rgb = [181, 140, 255];
const MINT: Rgb = [83, 216, 168];
const ROSE: Rgb = [244, 109, 134];
const BLUE: Rgb = [122, 164, 255];
const ORANGE: Rgb = [232, 145, 90];
const LIME: Rgb = [155, 216, 94];
const SKY: Rgb = [94, 194, 255];
const ORCHID: Rgb = [233, 139, 216];
const OLIVE: Rgb = [216, 208, 106];
const SLATE: Rgb = [143, 155, 184];
const STEEL: Rgb = [111, 129, 164];
const TEAL: Rgb = [91, 184, 212];

function rgb([r, g, b]: Rgb): string {
  return `rgb(${r}, ${g}, ${b})`;
}

function alpha([r, g, b]: Rgb, opacity: number): string {
  return `rgba(${r}, ${g}, ${b}, ${opacity})`;
}

function mix(from: Rgb, to: Rgb, amount: number): Rgb {
  const channel = (start: number, end: number) => Math.round(start + (end - start) * amount);
  return [channel(from[0], to[0]), channel(from[1], to[1]), channel(from[2], to[2])];
}

/** Derives every state of a lit block from its hue, so all blocks glow alike. */
function glowColor(hue: Rgb): GlowColor {
  return {
    fill: rgb(hue),
    stroke: rgb(mix(hue, WHITE, 0.45)),
    glow: alpha(hue, 0.55),
    core: rgb(mix(hue, WHITE, 0.85)),
  };
}

// Tier 2: foundation.

const surface = {
  base: '#0b0e13',
  /** The time area behind the notes, a step darker than the base. */
  sunken: '#07090d',
  raised: '#131820',
};

const text = {
  primary: '#e6edf7',
  secondary: '#9aa8c4',
  muted: '#5f6b80',
};

/** Hairlines and quiet fills, from faintest to strongest. */
const line = {
  faint: alpha(INK, 0.04),
  panel: alpha(INK, 0.1),
  strong: alpha(INK, 0.14),
  hover: alpha(INK, 0.28),
};

const accent = {
  amber: rgb(AMBER),
  amberBright: rgb(AMBER_BRIGHT),
};

/** Track colors in the order tracks pick them. */
const tracks: readonly GlowColor[] = [
  CYAN,
  AMBER,
  VIOLET,
  MINT,
  ROSE,
  BLUE,
  ORANGE,
  LIME,
  SKY,
  ORCHID,
  OLIVE,
  SLATE,
].map(glowColor);

const harmony = {
  root: glowColor(AMBER),
  chordTone: glowColor(CYAN),
  tension: glowColor(VIOLET),
  nonChord: glowColor(STEEL),
  fallback: glowColor(TEAL),
} satisfies Record<ChordRole | 'fallback', GlowColor>;

/** Velocity color ramp, from soft to peak. */
const velocityStops: readonly { readonly at: number; readonly label: string; readonly hue: Rgb }[] =
  [
    { at: 0, label: 'Soft', hue: [66, 98, 152] },
    { at: 0.4, label: 'Medium', hue: [72, 186, 214] },
    { at: 0.72, label: 'Strong', hue: [242, 178, 86] },
    { at: 1, label: 'Peak', hue: [255, 114, 126] },
  ];

const typography = {
  sans: "'Riffra Inter', 'Riffra Music', sans-serif",
  mono: "'Riffra JetBrains Mono', 'Riffra Music', monospace",
};

// Tier 3: components.

/** The parts of the timeline's geometry that follow the room it has. */
export interface TimelineMeasures {
  /** Seconds in view. */
  readonly windowSec: number;
  /** Width of the column that names what is drawn beside it. */
  readonly gutterWidth: number;
  /** Space before the labels in the gutter. */
  readonly labelInset: number;
  /** Whether labels without enough room shrink or are left out instead of being cut off. */
  readonly fitLabels: boolean;
}

const REGULAR_MEASURES: TimelineMeasures = {
  windowSec: 8,
  gutterWidth: 64,
  labelInset: 8,
  fitLabels: false,
};

/** Fewer seconds and a slimmer gutter, so chord names stay readable. */
const COMPACT_MEASURES: TimelineMeasures = {
  windowSec: 6,
  gutterWidth: 52,
  labelInset: 4,
  fitLabels: true,
};

export const TOKENS = {
  surface,
  text,
  line,
  accent,
  typography,
  tracks,
  harmony,
  /** Resting opacity of a block by the category of its track. */
  categoryAlpha: {
    vocal: 0.96,
    lead: 0.94,
    bass: 0.9,
    arp: 0.86,
    chords: 0.72,
    drums: 0.8,
  } satisfies Record<TrackCategory, number>,
  /** How fast a block's attack glow and afterglow fade, per second. */
  decay: {
    attackGlowRate: 5.5,
    afterglowRate: 3.8,
  },
  control: {
    surface: surface.raised,
    border: line.strong,
    borderHover: line.hover,
    text: text.primary,
    chevron: text.secondary,
  },
  timeline: {
    playheadRatio: 0.28,
    measures: {
      wide: REGULAR_MEASURES,
      short: COMPACT_MEASURES,
      stacked: COMPACT_MEASURES,
      vertical: REGULAR_MEASURES,
    } satisfies Record<Arrangement, TimelineMeasures>,
    rulerHeight: 24,
    chordLaneHeight: 36,
    sustainLaneHeight: 22,
    drumRowMaxHeight: 22,
    drumAreaMaxRatio: 0.36,
    pitchPadding: 3,
    minPitchSpan: 18,
    defaultMinMidi: 48,
    defaultMaxMidi: 84,
    noteCornerRadius: 3,
    soloVelocityThreshold: 104,
    keyboard: {
      white: '#b3bcc3',
      black: '#10161b',
      label: '#25343a',
      seam: 'rgba(37, 52, 58, 0.22)',
    },
    grid: {
      blackKeyBand: alpha(WHITE, 0.014),
      octaveLine: line.panel,
      barLine: line.strong,
      beatLine: line.faint,
    },
    playhead: {
      line: accent.amberBright,
      glow: alpha(AMBER, 0.22),
      wash: alpha(AMBER, 0.07),
      washEdge: alpha(AMBER, 0),
      /** Outer edge of a block's flare on the playhead. */
      flareEdge: alpha(WHITE, 0),
    },
    chordLane: {
      fill: alpha(INK, 0.045),
      activeFill: alpha(AMBER, 0.12),
      underlineTrack: alpha(AMBER, 0.18),
      underline: accent.amber,
    },
    sustain: {
      fill: alpha(CYAN, 0.22),
      activeFill: alpha(AMBER, 0.5),
    },
    drums: {
      regular: glowColor(CYAN),
      accent: glowColor(AMBER),
      altRow: alpha(INK, 0.018),
    },
  },
  circle: {
    viewBoxSize: 200,
    center: 100,
    outerRadius: 97,
    innerRadius: 70,
    labelRadius: 83.5,
    wedgeGapRad: 0.02,
    /** Orbit of the chord shape's vertices, just inside the ring. */
    chordRadius: 63,
    tonicDotOrbit: 73.5,
    tonicDotRadius: 1.8,
    wedge: alpha(INK, 0.085),
    label: {
      chordTone: accent.amberBright,
      inKey: '#b9c4d3',
      outside: '#434e61',
    },
    tonicDot: '#b9c4d3',
    shape: {
      stroke: accent.amber,
      fill: alpha(AMBER, 0.09),
      glow: alpha(AMBER, 0.42),
      node: accent.amberBright,
      nodeRadius: 3,
      rootRadius: 5.2,
      rootRingRadius: 9,
    },
    centerText: {
      primary: accent.amberBright,
      secondary: text.secondary,
      /** Halo behind the center text, so chord lines never cut through it. */
      halo: surface.base,
    },
    motion: {
      /** Seconds for the shape's vertices to glide to a new chord. */
      morphSec: 0.34,
      /** Seconds for the key tint to move to a new key. */
      keyMorphSec: 0.9,
      attackRate: 5,
      beatPulseRate: 9,
      releaseRate: 5,
    },
  },
} as const;

/** Returns the color of the velocity ramp at a MIDI velocity. */
export function velocityColor(velocity: number): GlowColor {
  const ratio = Math.min(1, Math.max(0, velocity / 127));
  const upperIndex = Math.max(
    1,
    velocityStops.findIndex((stop) => ratio <= stop.at),
  );
  const lower = velocityStops[upperIndex - 1];
  const upper = velocityStops[upperIndex];
  if (!lower || !upper) throw new Error('the velocity ramp needs a stop on both sides');
  return glowColor(mix(lower.hue, upper.hue, (ratio - lower.at) / (upper.at - lower.at)));
}

/** The velocity ramp's stops as legend entries, softest first. */
export const VELOCITY_LEGEND = velocityStops.map(({ label, hue }) => ({ label, color: rgb(hue) }));

/** Returns the color of the Track at a position; the palette repeats. */
export function trackColor(trackIndex: number): GlowColor {
  return tracks[trackIndex % tracks.length] ?? glowColor(CYAN);
}
