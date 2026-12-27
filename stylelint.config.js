const fontSizeScale = ['/^var\\(--font-size-/', 'inherit'];

/** @type {import('stylelint').Config} */
export default {
  ignoreFiles: ['**/dist/**', '**/node_modules/**'],
  rules: {
    'color-no-hex': true,
    'color-named': 'never',
    // Cross-panel layering and type sizes go through the scales in styles/tokens.css.
    'declaration-property-value-allowed-list': {
      'z-index': ['/^var\\(--z-/'],
      'font-size': fontSizeScale,
    },
    // Spacing uses the --space-* scale; only hairline (1px) offsets stay literal.
    'declaration-property-value-disallowed-list': {
      '/^(padding|margin|gap|row-gap|column-gap)/': [
        '/(^|[\\s(,+-])([2-9](\\.\\d+)?|\\d{2,}(\\.\\d+)?|1\\.\\d*[1-9]\\d*)px/',
      ],
    },
  },
  overrides: [
    {
      files: [
        'apps/desktop/src/styles/tokens.css',
        'apps/desktop/src/styles/BrandTokens.module.css',
        'apps/desktop/src/styles/PianoKeyTokens.module.css',
        'apps/desktop/src/styles/TimelineTokens.module.css',
      ],
      rules: { 'color-no-hex': null, 'color-named': null },
    },
    {
      /*
       * Canvas compositions (timeline lanes, piano keys, grid lines) own
       * internal stacking ladders; their region roots are isolated so the
       * raw values never compete across panels.
       */
      files: [
        'apps/desktop/src/features/timeline/TimelineView.module.css',
        'apps/desktop/src/features/timeline/TimelineRuler.module.css',
        'apps/desktop/src/features/timeline/TrackHeader.module.css',
        'apps/desktop/src/features/timeline/TimelineClip.module.css',
        'apps/desktop/src/features/timeline/content/ClipContent.module.css',
        'apps/desktop/src/features/timeline/AutomationLane.module.css',
        'apps/desktop/src/features/midi-editor/MidiEditorPanel.module.css',
        'apps/desktop/src/features/midi-editor/PianoKeyboard.module.css',
        'apps/desktop/src/features/midi-editor/NoteLane.module.css',
        'apps/desktop/src/features/live-input/MusicalTypingKeyboard.module.css',
      ],
      rules: {
        'declaration-property-value-allowed-list': { 'font-size': fontSizeScale },
      },
    },
  ],
};
