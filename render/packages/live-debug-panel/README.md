# Live-debug panel

Optional developer UI for the generated product debug catalog, written as plain
DOM over `@rusty-engine/live-debug-client`. It forwards raw command lines and
shows engine diagnostics and product/runtime telemetry. It does not read
gameplay state, render game elements or define commands.

`pnpm --dir render run build` writes one
import-closed ES module to `render/artifacts/live-debug-panel` (ignored build
output). The runtime pack installs it at `share/browser/engine/live-debug-panel`,
and its browser shell maps it to the `@rusty-engine/live-debug` import:

```ts
import { mountLiveDebugPanel, mountRendererMetricsWidget } from '@rusty-engine/live-debug';

const debugPanel = await mountLiveDebugPanel(debugElement, {
  enabled: true,
  presentation: 'dock', // 'inline' | 'dock' | 'overlay'
  // Omit transport for the same-origin product-host endpoints.
});
const metrics = mountRendererMetricsWidget(metricsElement, { initiallyVisible: true });

// When the product-owned UI is removed:
debugPanel.dispose();
metrics.dispose();
```

A page that has its players or testers type game lines into the console can
also pass these, here or as the `options` of a developer shell's console:

```ts
const debugPanel = await mountLiveDebugPanel(debugElement, {
  enabled: true,
  transport: myTransport, // sends the game's own lines to the game
  suggest: async (line, signal) => [
    { line: 'go keeper', description: 'The keeper, 4 m away.' },
    { line: 'go cellar', description: 'The cellar.', label: 'place', refusal: 'The trapdoor is shut.' },
  ],
  sendWhileRunning: true,
  compact: true,
});
debugPanel.focus(); // the cursor goes in the line as soon as it is connected
debugPanel.refreshSuggestions(); // the world moved on: ask again for the same line
```

- `suggest` answers for the whole line as typed, in place of the catalogue's
  commands; read those with `transport.catalog()` to offer them too. An answer
  that comes after a newer question is dropped. Tab puts in the first one.
- `sendWhileRunning` keeps the line usable while commands run. Each answer
  appears under its own line, whichever comes first.
- `compact` shows only the answers, the suggestions and the line, which stays
  at the bottom while the newest answer is kept in view. It is 22rem high;
  set `--rusty-live-debug-height` (any CSS height) on an ancestor to change it.
  It reads no diagnostics.

`initiallyVisible` sets the shared renderer-widget state once; omitting it
keeps the Engine default (hidden). The console commands `engine.renderer.show`,
`.hide`, `.toggle` and `.status` change that shared state.
