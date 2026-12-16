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
  app: [],
  features: ['app'],
  session: ['app', 'features', 'styles'],
  native: ['app', 'features', 'session', 'shared'],
  shared: ['app', 'features', 'session', 'native'],
  model: ['app', 'features', 'session', 'native', 'shared', 'styles'],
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

function desktopLayerConfig(layer) {
  const restrictedImports = {
    patterns: layerImportPatterns(layer, LAYER_FORBIDDEN_IMPORTS[layer]),
  };
  if (layer !== 'native') {
    restrictedImports.paths = TAURI_RESTRICTED_PATHS;
  }
  return {
    files: [`apps/desktop/src/${layer}/**/*.{ts,tsx}`],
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
      'react-hooks/exhaustive-deps': 'warn',
      'react-refresh/only-export-components': ['warn', { allowConstantExport: true }],
      'unused-imports/no-unused-imports': 'error',
      '@typescript-eslint/no-unused-vars': 'off',
      '@typescript-eslint/no-explicit-any': 'warn',
      '@typescript-eslint/no-floating-promises': 'error',
      '@typescript-eslint/await-thenable': 'error',
      '@typescript-eslint/no-misused-promises': 'warn',
      '@typescript-eslint/consistent-type-imports': 'warn',
      'no-restricted-imports': [
        'error',
        {
          paths: TAURI_RESTRICTED_PATHS,
        },
      ],
    },
  },
  ...['app', 'features', 'session', 'native', 'shared', 'model'].map(desktopLayerConfig),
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
