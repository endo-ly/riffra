import { formatMusicSymbol } from '../../format';
import type { VisualChord, VisualKey, VisualSnapshot } from '../../generated';
import {
  circleOfFifthsAngle,
  circleOfFifthsIndex,
  clamp01,
  easeOutCubic,
  expDecay,
  lerpAngle,
  shortestAngle,
} from '../../math';
import { findChordIndexAt, findFirstAtOrAfter, findSectionAt } from '../../query';
import { TOKENS } from './tokens';

const SVG_NS = 'http://www.w3.org/2000/svg';
const FIFTHS_LABELS = ['C', 'G', 'D', 'A', 'E', 'B', 'G♭', 'D♭', 'A♭', 'E♭', 'B♭', 'F'] as const;
const SLOT_ANGLE = Math.PI / 6;
/** Widest the center chord label may grow, in view box units. */
const CENTER_TEXT_WIDTH = 92;
/** Gap below which two chords count as one continuous progression. */
const CONTIGUOUS_GAP_SEC = 0.05;

interface SlotNodes {
  wedge: SVGPathElement;
  label: SVGTextElement;
}

/** One vertex of the chord shape. */
interface ShapeVertex {
  angle: number;
  root: boolean;
}

/**
 * SVG Circle of Fifths with C fixed at twelve o'clock.
 *
 * The ring stays quiet: wedges of the current key are only faintly lifted.
 * The sounding chord is drawn as a shape inside the ring, its tones joined by
 * lines in fifth order, so each chord quality has a recognizable geometry. The
 * root is the vertex with the larger node and a ring. On a chord change the
 * vertices glide from the previous chord's tones to the new ones; on a key
 * change the key tint and the tonic mark glide to the new key. Every value is
 * a pure function of `timeSec`. All nodes are allocated once and updated
 * through attributes during `render()`.
 */
export class CircleOfFifthsView {
  readonly element: HTMLElement;
  private readonly slots: SlotNodes[] = [];
  private readonly tonicDot: SVGCircleElement;
  private readonly shapeGlow: SVGPathElement;
  private readonly shapeLine: SVGPathElement;
  private readonly nodes: SVGCircleElement[] = [];
  private readonly rootRing: SVGCircleElement;
  private readonly rootRipple: SVGCircleElement;
  private readonly centerPrimary: SVGTextElement;
  private readonly centerSecondary: SVGTextElement;
  /** Last drawn key frame, shape geometry, and center text, to skip unchanged writes. */
  private keyFrame: {
    key: VisualKey | undefined;
    from: VisualKey | undefined;
    progress: number;
    chord: VisualChord | undefined;
  } | null = null;
  private shapeGeometry: {
    chord: VisualChord;
    previous: VisualChord | undefined;
    contiguous: boolean;
    morph: number;
    radius: number;
    vertices: ShapeVertex[];
    points: readonly [number, number][];
    path: string;
  } | null = null;
  private writtenPath = '';
  private center = { primary: '', secondary: '' };

  constructor(doc: Document) {
    const C = TOKENS.circle;
    const shape = C.shape;

    this.element = doc.createElement('div');
    this.element.className = 'sc-circle';
    this.element.setAttribute('data-role', 'circle-of-fifths');

    const svg = createSvg(doc, 'svg', {
      class: 'sc-circle-svg',
      viewBox: `0 0 ${C.viewBoxSize} ${C.viewBoxSize}`,
      role: 'img',
      'aria-label': 'Circle of Fifths',
    });

    for (let slotIndex = 0; slotIndex < 12; slotIndex += 1) {
      const angle = slotAngle(slotIndex);
      const wedge = createSvg(doc, 'path', { 'data-slot': slotIndex, d: describeWedge(angle) });
      const [x, y] = pointAt(angle, C.labelRadius);
      const label = createSvg(doc, 'text', {
        x: x.toFixed(2),
        y: y.toFixed(2),
        'text-anchor': 'middle',
        'dominant-baseline': 'central',
        'font-size': 11.5,
        'font-weight': 600,
        'font-family': TOKENS.typography.sans,
      });
      label.textContent = FIFTHS_LABELS[slotIndex] ?? null;
      svg.append(wedge, label);
      this.slots.push({ wedge, label });
    }

    this.tonicDot = createSvg(doc, 'circle', {
      'data-role': 'circle-tonic',
      r: C.tonicDotRadius,
      fill: C.tonicDot,
    });
    this.shapeGlow = createSvg(doc, 'path', {
      fill: 'none',
      stroke: shape.glow,
      'stroke-linejoin': 'round',
      'stroke-linecap': 'round',
    });
    this.shapeLine = createSvg(doc, 'path', {
      'data-role': 'chord-shape',
      fill: shape.fill,
      stroke: shape.stroke,
      'stroke-linejoin': 'round',
      'stroke-linecap': 'round',
    });
    this.rootRipple = createSvg(doc, 'circle', { fill: 'none', stroke: shape.stroke });
    this.rootRing = createSvg(doc, 'circle', {
      'data-role': 'chord-root',
      fill: 'none',
      stroke: shape.stroke,
    });
    svg.append(this.tonicDot, this.shapeGlow, this.shapeLine, this.rootRipple, this.rootRing);

    for (let index = 0; index < 12; index += 1) {
      const node = createSvg(doc, 'circle', { 'data-role': 'chord-node', fill: shape.node });
      svg.appendChild(node);
      this.nodes.push(node);
    }

    this.centerPrimary = createCenterText(doc, C.center - 4, 700);
    this.centerPrimary.setAttribute('data-role', 'circle-chord-primary');
    this.centerPrimary.setAttribute('fill', C.centerText.primary);
    this.centerSecondary = createCenterText(doc, C.center + 15, 500);
    this.centerSecondary.setAttribute('data-role', 'circle-chord-secondary');
    this.centerSecondary.setAttribute('font-size', '10.5');
    this.centerSecondary.setAttribute('fill', C.centerText.secondary);
    svg.append(this.centerPrimary, this.centerSecondary);

    this.element.appendChild(svg);
  }

  render(snapshot: VisualSnapshot, timeSec: number): void {
    const chordIndex = findChordIndexAt(snapshot, timeSec);
    const chord = chordIndex < 0 ? undefined : snapshot.chords[chordIndex];
    const sounding = chord !== undefined && timeSec < chord.endSec ? chord : undefined;

    this.updateKey(snapshot, timeSec, sounding);
    this.updateShape(snapshot, timeSec, chordIndex);
    this.updateCenter(sounding);
  }

  /** Lifts the wedges of the key, gliding the tint and the tonic mark across a modulation. */
  private updateKey(
    snapshot: VisualSnapshot,
    timeSec: number,
    chord: VisualChord | undefined,
  ): void {
    const { wedge, label, motion } = TOKENS.circle;
    const section = findSectionAt(snapshot, timeSec);
    const key = section?.key;
    const from = section ? (findSectionAt(snapshot, section.startSec - 1e-6)?.key ?? key) : key;
    const progress = section ? easeOutCubic((timeSec - section.startSec) / motion.keyMorphSec) : 1;
    const drawn = this.keyFrame;
    if (
      drawn &&
      drawn.key === key &&
      drawn.from === from &&
      drawn.progress === progress &&
      drawn.chord === chord
    )
      return;
    this.keyFrame = { key, from, progress, chord };

    const current = slotSet(key?.scalePcs ?? []);
    const before = slotSet(from?.scalePcs ?? []);
    const chordTones = slotSet(chord?.tonesPc ?? []);
    this.slots.forEach((slot, slotIndex) => {
      const membership =
        (before.has(slotIndex) ? 1 - progress : 0) + (current.has(slotIndex) ? progress : 0);
      // The out-of-key fill equals the key fill at 30% opacity, so the tint blends continuously.
      slot.wedge.setAttribute('fill', wedge);
      slot.wedge.setAttribute('fill-opacity', (0.3 + membership * 0.7).toFixed(3));
      slot.label.setAttribute(
        'fill',
        chordTones.has(slotIndex)
          ? label.chordTone
          : membership >= 0.5
            ? label.inKey
            : label.outside,
      );
    });

    this.updateTonic(key, from, progress);
  }

  private updateTonic(
    key: VisualKey | undefined,
    from: VisualKey | undefined,
    progress: number,
  ): void {
    const C = TOKENS.circle;
    if (key?.tonicPc === undefined) {
      hide(this.tonicDot);
      return;
    }
    const target = circleOfFifthsAngle(key.tonicPc);
    const start = from?.tonicPc === undefined ? target : circleOfFifthsAngle(from.tonicPc);
    const [x, y] = pointAt(lerpAngle(start, target, progress), C.tonicDotOrbit);
    this.tonicDot.removeAttribute('visibility');
    this.tonicDot.setAttribute('cx', x.toFixed(2));
    this.tonicDot.setAttribute('cy', y.toFixed(2));
    this.tonicDot.setAttribute('visibility', 'visible');
  }

  /** Draws the chord as a shape whose vertices glide in from the previous chord. */
  private updateShape(snapshot: VisualSnapshot, timeSec: number, chordIndex: number): void {
    const C = TOKENS.circle;
    const { shape, motion } = C;
    const chord = chordIndex < 0 ? undefined : snapshot.chords[chordIndex];
    const presence = !chord
      ? 0
      : timeSec < chord.endSec
        ? 1
        : expDecay(timeSec - chord.endSec, motion.releaseRate);
    if (!chord || presence < 0.01) {
      this.hideShape();
      return;
    }

    const previous = snapshot.chords[chordIndex - 1];
    const contiguous =
      previous !== undefined && chord.startSec - previous.endSec <= CONTIGUOUS_GAP_SEC;
    const elapsed = timeSec - chord.startSec;
    const morph = easeOutCubic(elapsed / motion.morphSec);
    const attack = expDecay(elapsed, motion.attackRate);
    const beatPulse = expDecay(timeSec - lastBeatTime(snapshot, timeSec), motion.beatPulseRate);
    // A chord after silence grows out from the center instead of gliding.
    const radius = C.chordRadius * (contiguous ? 1 : 0.55 + morph * 0.45);

    const geometry = this.geometryFor(chord, previous, contiguous, morph, radius);
    const { vertices, points, path } = geometry;

    this.shapeLine.removeAttribute('visibility');
    this.shapeGlow.removeAttribute('visibility');
    if (this.writtenPath !== path) {
      this.writtenPath = path;
      this.shapeLine.setAttribute('d', path);
      this.shapeGlow.setAttribute('d', path);
    }
    this.shapeLine.setAttribute('stroke-width', (1.5 + attack * 1.3).toFixed(2));
    this.shapeLine.setAttribute('opacity', presence.toFixed(3));
    this.shapeLine.setAttribute('visibility', 'visible');
    this.shapeGlow.setAttribute('stroke-width', (5 + attack * 9).toFixed(2));
    this.shapeGlow.setAttribute('opacity', (presence * (0.18 + attack * 0.6)).toFixed(3));
    this.shapeGlow.setAttribute('visibility', 'visible');

    this.nodes.forEach((node, index) => {
      const vertex = vertices[index];
      const point = points[index];
      if (!vertex || !point) {
        hide(node);
        return;
      }
      const size = vertex.root ? shape.rootRadius : shape.nodeRadius;
      setCircle(node, point, size * (1 + beatPulse * 0.3), presence);
    });

    const rootIndex = vertices.findIndex((vertex) => vertex.root);
    const rootPoint = points[rootIndex];
    if (!rootPoint) {
      hide(this.rootRing);
      hide(this.rootRipple);
      return;
    }
    // Each new root sends one ripple outward from its ring.
    setCircle(this.rootRing, rootPoint, shape.rootRingRadius, presence * 0.7);
    this.rootRing.setAttribute('stroke-width', '1.2');
    setCircle(
      this.rootRipple,
      rootPoint,
      shape.rootRingRadius * (1 + (1 - attack) * 1.4),
      presence * attack * 0.85,
    );
    this.rootRipple.setAttribute('stroke-width', (0.6 + attack * 1.6).toFixed(2));
  }

  /** Returns the chord shape, reusing the previous one while the chord and its morph hold. */
  private geometryFor(
    chord: VisualChord,
    previous: VisualChord | undefined,
    contiguous: boolean,
    morph: number,
    radius: number,
  ): NonNullable<CircleOfFifthsView['shapeGeometry']> {
    const cached = this.shapeGeometry;
    if (
      cached &&
      cached.chord === chord &&
      cached.previous === previous &&
      cached.contiguous === contiguous &&
      cached.morph === morph &&
      cached.radius === radius
    )
      return cached;
    const starts =
      contiguous && previous !== undefined
        ? chordVertices(previous).map((vertex) => vertex.angle)
        : [];
    const vertices = chordVertices(chord).map((target) => ({
      angle: lerpAngle(nearestAngle(starts, target.angle), target.angle, morph),
      root: target.root,
    }));
    const points = vertices.map((vertex) => pointAt(vertex.angle, radius));
    this.shapeGeometry = {
      chord,
      previous,
      contiguous,
      morph,
      radius,
      vertices,
      points,
      path: describeShape(points),
    };
    return this.shapeGeometry;
  }

  private hideShape(): void {
    for (const element of [this.shapeLine, this.shapeGlow, this.rootRing, this.rootRipple]) {
      hide(element);
    }
    for (const node of this.nodes) hide(node);
    this.writtenPath = '';
  }

  private updateCenter(chord: VisualChord | undefined): void {
    const symbol = chord ? formatMusicSymbol(chord.symbol) : '';
    const degree = chord?.degree ? formatMusicSymbol(chord.degree) : '';
    const primary = degree || symbol;
    const secondary = degree ? symbol : '';
    if (this.center.primary !== primary) {
      this.center.primary = primary;
      this.centerPrimary.textContent = primary;
      this.centerPrimary.setAttribute('font-size', centerFontSize(primary));
    }
    if (this.center.secondary !== secondary) {
      this.center.secondary = secondary;
      this.centerSecondary.textContent = secondary;
    }
  }
}

/** The chord's distinct tones in fifth order, with its root marked. */
function chordVertices(chord: VisualChord): ShapeVertex[] {
  const slots = [...new Set(chord.tonesPc.map(circleOfFifthsIndex))].sort((a, b) => a - b);
  const rootSlot = chord.rootPc === undefined ? -1 : circleOfFifthsIndex(chord.rootPc);
  return slots.map((slot) => ({ angle: slotAngle(slot), root: slot === rootSlot }));
}

/** Returns the angle in `candidates` closest to `target`, or `target` when there is none. */
function nearestAngle(candidates: readonly number[], target: number): number {
  let best = target;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const candidate of candidates) {
    const distance = Math.abs(shortestAngle(candidate, target));
    if (distance < bestDistance) {
      best = candidate;
      bestDistance = distance;
    }
  }
  return best;
}

function lastBeatTime(snapshot: VisualSnapshot, timeSec: number): number {
  const index = findFirstAtOrAfter(snapshot.beats, timeSec + 1e-9) - 1;
  return snapshot.beats[index]?.t ?? Number.NEGATIVE_INFINITY;
}

function slotAngle(slot: number): number {
  return -Math.PI / 2 + slot * SLOT_ANGLE;
}

function pointAt(angle: number, radius: number): [number, number] {
  const { center } = TOKENS.circle;
  return [center + Math.cos(angle) * radius, center + Math.sin(angle) * radius];
}

function describeShape(points: readonly [number, number][]): string {
  const path = points
    .map(([x, y], index) => `${index === 0 ? 'M' : 'L'} ${x.toFixed(2)} ${y.toFixed(2)}`)
    .join(' ');
  return points.length > 2 ? `${path} Z` : path;
}

function setCircle(
  circle: SVGCircleElement,
  [x, y]: [number, number],
  radius: number,
  opacity: number,
): void {
  circle.removeAttribute('visibility');
  circle.setAttribute('cx', x.toFixed(2));
  circle.setAttribute('cy', y.toFixed(2));
  circle.setAttribute('r', radius.toFixed(2));
  circle.setAttribute('opacity', clamp01(opacity).toFixed(3));
  circle.setAttribute('visibility', 'visible');
}

/**
 * Hides an element and drops its per-frame attributes. Visible elements first
 * drop `visibility` and set it last, so every frame writes attributes in the
 * same order whatever the previous frame showed.
 */
function hide(element: SVGElement): void {
  for (const name of ['d', 'cx', 'cy', 'r', 'opacity', 'stroke-width']) {
    element.removeAttribute(name);
  }
  element.setAttribute('visibility', 'hidden');
}

function slotSet(pitchClasses: readonly number[]): Set<number> {
  return new Set(pitchClasses.map(circleOfFifthsIndex));
}

/** Shrinks long chord names so they stay inside the chord shape's orbit. */
function centerFontSize(text: string): string {
  const fitted = CENTER_TEXT_WIDTH / (Math.max(1, text.length) * 0.68);
  return Math.min(18, fitted).toFixed(1);
}

function createSvg<K extends keyof SVGElementTagNameMap>(
  doc: Document,
  tag: K,
  attributes: Record<string, string | number>,
): SVGElementTagNameMap[K] {
  const element = doc.createElementNS(SVG_NS, tag);
  for (const [name, value] of Object.entries(attributes)) {
    element.setAttribute(name, String(value));
  }
  return element;
}

/** Center text keeps a halo of the background so chord lines never cut through it. */
function createCenterText(doc: Document, y: number, fontWeight: number): SVGTextElement {
  const { center, centerText } = TOKENS.circle;
  return createSvg(doc, 'text', {
    x: center,
    y,
    'text-anchor': 'middle',
    'dominant-baseline': 'central',
    'font-weight': fontWeight,
    'font-family': TOKENS.typography.sans,
    stroke: centerText.halo,
    'stroke-width': 4,
    'stroke-linejoin': 'round',
    'paint-order': 'stroke',
  });
}

/** Describes the ring segment centered on `angle`, leaving a small gap to each neighbor. */
function describeWedge(angle: number): string {
  const { outerRadius, innerRadius, wedgeGapRad } = TOKENS.circle;
  const start = angle - SLOT_ANGLE / 2 + wedgeGapRad;
  const end = angle + SLOT_ANGLE / 2 - wedgeGapRad;
  const point = (theta: number, radius: number) =>
    pointAt(theta, radius)
      .map((value) => value.toFixed(2))
      .join(' ');
  return [
    `M ${point(start, outerRadius)}`,
    `A ${outerRadius} ${outerRadius} 0 0 1 ${point(end, outerRadius)}`,
    `L ${point(end, innerRadius)}`,
    `A ${innerRadius} ${innerRadius} 0 0 0 ${point(start, innerRadius)}`,
    'Z',
  ].join(' ');
}
