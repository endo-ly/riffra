import interUrl from '@fontsource-variable/inter/files/inter-latin-wght-normal.woff2?url';
import jetBrainsMonoUrl from '@fontsource-variable/jetbrains-mono/files/jetbrains-mono-latin-wght-normal.woff2?url';
import notoMusicUrl from '@fontsource/noto-music/files/noto-music-music-400-normal.woff2?url';

/**
 * Fonts bundled with the theme, so the Desktop and every external video tool
 * draw the same glyphs. Their names carry a `Riffra` prefix so they never
 * collide with a font of the same name installed on the viewer's machine.
 * Inter and JetBrains Mono have no `♭` `♯`, so chord accidentals come from
 * Noto Music.
 */
export const STUDIO_CONSOLE_FONT_FACES = `
@font-face {
  font-family: 'Riffra Inter';
  font-weight: 100 900;
  font-style: normal;
  src: url("${interUrl}") format('woff2');
}

@font-face {
  font-family: 'Riffra JetBrains Mono';
  font-weight: 100 800;
  font-style: normal;
  src: url("${jetBrainsMonoUrl}") format('woff2');
}

@font-face {
  font-family: 'Riffra Music';
  font-weight: 400;
  font-style: normal;
  unicode-range: U+2669-266F;
  src: url("${notoMusicUrl}") format('woff2');
}
`;

/**
 * What to wait for before the first frame. A font with a `unicode-range` loads
 * only when asked for characters inside it, so `Riffra Music` names its own.
 */
export const STUDIO_CONSOLE_FONT_LOADS: readonly { font: string; text?: string }[] = [
  { font: "600 13px 'Riffra Inter'" },
  { font: "500 10px 'Riffra JetBrains Mono'" },
  { font: "400 13px 'Riffra Music'", text: '♭♯' },
];
