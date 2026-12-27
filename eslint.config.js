import { readdirSync } from 'node:fs';
import js from '@eslint/js';
import tseslint from 'typescript-eslint';
import reactHooks from 'eslint-plugin-react-hooks';
import reactRefresh from 'eslint-plugin-react-refresh';
import unusedImports from 'eslint-plugin-unused-imports';
import globals from 'globals';
import prettier from 'eslint-config-prettier';

const TAURI_RESTRICTED_PATHS = [
  {
    name: '@tauri-apps/api/core',
    message: 'Import Tauri commands through src/native.',
  },
  {
    name: '@tauri-apps/api/event',
    message: 'Import Tauri events through src/native.',
  },
  {
    name: '@tauri-apps/api/window',
    message: 'Import Tauri window APIs through src/native.',
  },
  {
    name: '@tauri-apps/plugin-dialog',
    message: 'Import Tauri dialogs through src/native.',
  },
];

const LAYER_FORBIDDEN_IMPORTS = {
  web: ['features', 'model'],
  app: ['web', 'mobile'],
  mobile: ['web', 'app'],
  features: ['web', 'app', 'mobile'],
  session: ['web', 'app', 'mobile', 'features', 'styles'],
  native: ['web', 'app', 'mobile', 'features', 'session', 'shared'],
  shared: ['web', 'app', 'mobile', 'features', 'session', 'native'],
  model: ['web', 'app', 'mobile', 'features', 'session', 'native', 'shared', 'styles'],
};

function layerImportPatterns(fromLayer, forbiddenLayers) {
  return forbiddenLayers.map((layer) => ({
    group: [
      `@/${layer}`,
      `@/${layer}/**`,
      `../${layer}`,
      `../${layer}/**`,
      `**/../${layer}`,
      `**/../${layer}/**`,
    ],
    message: `${fromLayer} must not import from ${layer}; dependencies flow only to lower layers.`,
  }));
}

/** `app` and `features` reach the session only through its public entry. */
const SESSION_INTERNAL_PATTERN = {
  group: [
    '@/session/*',
    '@/session/**',
    '../session',
    '../session/*',
    '../session/**',
    '**/../session',
    '**/../session/*',
    '**/../session/**',
  ],
  message: 'Import the session through @/session.',
};

const FEATURE_NAMES = readdirSync(new URL('apps/desktop/src/features', import.meta.url), {
  withFileTypes: true,
})
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name);

function crossFeaturePattern(feature) {
  return {
    group: FEATURE_NAMES.filter((name) => name !== feature).flatMap((name) => [
      `@/features/${name}`,
      `@/features/${name}/**`,
      `../${name}`,
      `../${name}/**`,
      `**/../${name}`,
      `**/../${name}/**`,
    ]),
    message: `the ${feature} feature must not import another feature.`,
  };
}

const MOBILE_FEATURE_IMPORT_REGEX = String.raw`^(?:@/features|(?:\.\./)+features)(?:/|$)(?!(?:showcase|timeline/(?:content|model|hooks/useWaveformAnalyses))(?:/|$))`;

function mobileFeaturePattern() {
  return {
    regex: MOBILE_FEATURE_IMPORT_REGEX,
    message: 'mobile may only import the shared Showcase and Timeline parts of features.',
  };
}

function desktopLayerConfig(layer, extraPatterns = [], directory = layer) {
  const restrictedImports = {
    patterns: [...layerImportPatterns(layer, LAYER_FORBIDDEN_IMPORTS[layer]), ...extraPatterns],
  };
  if (layer !== 'native') {
    restrictedImports.paths = TAURI_RESTRICTED_PATHS;
  }
  return {
    files: [`apps/desktop/src/${directory}/**/*.{ts,tsx}`],
    rules: {
      'no-restricted-imports': ['error', restrictedImports],
    },
  };
}

export default tseslint.config(
  {
    ignores: [
      'dist',
      'apps/desktop/dist',
      'apps/desktop/build',
      'coverage',
      'node_modules',
      'target',
      '.artifacts',
      'apps/desktop/src-tauri',
      'native',
      'apps/desktop/src/model/generated',
      'packages/visual-renderer/dist',
      'packages/visual-renderer/src/generated',
      '*.config.ts',
    ],
  },
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...tseslint.configs.stylistic,
  {
    files: ['**/*.{js,mjs,cjs}'],
    languageOptions: {
      globals: { ...globals.node },
    },
  },
  {
    files: ['**/*.{ts,tsx}'],
    languageOptions: {
      ecmaVersion: 2022,
      globals: { ...globals.browser, ...globals.node },
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    plugins: {
      'react-hooks': reactHooks,
      'react-refresh': reactRefresh,
      'unused-imports': unusedImports,
    },
    rules: {
      'react-hooks/rules-of-hooks': 'error',
      'react-hooks/exhaustive-deps': 'error',
      'react-refresh/only-export-components': ['warn', { allowConstantExport: true }],
      'unused-imports/no-unused-imports': 'error',
      '@typescript-eslint/no-unused-vars': 'off',
      '@typescript-eslint/no-explicit-any': 'error',
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/await-thenable': 'error',
      '@typescript-eslint/no-misused-promises': 'error',
      '@typescript-eslint/consistent-type-imports': 'error',
      'no-restricted-imports': [
        'error',
        {
          paths: TAURI_RESTRICTED_PATHS,
        },
      ],
    },
  },
  desktopLayerConfig('web', [SESSION_INTERNAL_PATTERN]),
  desktopLayerConfig('app', [SESSION_INTERNAL_PATTERN]),
  desktopLayerConfig('mobile', [SESSION_INTERNAL_PATTERN, mobileFeaturePattern()]),
  ...FEATURE_NAMES.map((feature) =>
    desktopLayerConfig(
      'features',
      [SESSION_INTERNAL_PATTERN, crossFeaturePattern(feature)],
      `features/${feature}`,
    ),
  ),
  ...['session', 'native', 'shared', 'model'].map((layer) => desktopLayerConfig(layer)),
  {
    files: ['apps/desktop/src/test/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: TAURI_RESTRICTED_PATHS,
        },
      ],
    },
  },
  {
    files: ['packages/visual-renderer/src/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: TAURI_RESTRICTED_PATHS,
          patterns: [
            {
              group: ['react', 'react/*', 'react-dom', 'react-dom/*', '@tauri-apps/*', '@/*'],
              message:
                'The visual renderer must stay independent of React, Tauri, and the Desktop app.',
            },
          ],
        },
      ],
    },
  },
  prettier,
);
