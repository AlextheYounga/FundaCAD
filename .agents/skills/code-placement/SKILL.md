---
name: code-placement
description: Where new code belongs in the FundaCAD codebase — which layer and module own presentation, reactive state, application orchestration, document behavior, geometry, persistence, native integration, and registration; which existing module to extend versus when a new module is justified; dependency directions; and where each kind of test goes. Use when adding or moving any code or file in FundaCAD (Vue frontend, Tauri shell, Rust crates, plugins, tests), when deciding extend-vs-create, when a change spans layers (frontend / engine / protocol / shell), or when checking a boundary such as the markRaw engine, the non-reactive document, Vue-free helpers, display-only state, geometry isolation, or plugin contributions.
---

# Code placement in FundaCAD

One executable, two processes: the Tauri shell (`src-tauri/`) with the Vue webview
(`src/`), and the geometry engine — the same executable started as
`fundacad --engine` — a worker supervised by `src-tauri/src/engine.rs`. The webview
owns the document; the engine owns geometry (OpenCASCADE, `crates/fundacad-geom`).

Read before placing anything unusual: `docs/ARCHITECTURE.md` (hard invariants,
state and lifetimes), `docs/ENGINE.md` (crates, tests, versioning),
`docs/PROTOCOL.md` (wire contract), `docs/PLUGINS.md`, `docs/DESIGN.md` (UI rules,
checklist), `docs/HARNESS.md`. This skill says where things go; those say why.

## The map

| Area | Path | Owns | Never |
|---|---|---|---|
| App wiring | `src/app/` | The composition root, the reactivity bridge, cross-cutting actions | Building UI; holding UI state |
| Document + domain state | `src/document/` | `DocumentStore`: the document, undo, display side-maps, the rebuild queue | Vue, three.js, geometry math |
| Wire client | `src/geometry/` | Protocol encode/decode/assemble, transports | Scene objects; document edits |
| Viewport | `src/viewport/` | three.js scene, selection, picking, clip, lights, path tracing | Document ownership; kernel math |
| UI helpers | `src/ui/` | Pure, headless-tested presentation logic (trees, menus, labels) | App orchestration |
| Base controls | `src/components/ui/` | Reusable Vue controls | Feature knowledge |
| Shell / overlays / home | `src/components/{shell,overlays,home}/` | The workspace cards, dialogs and panels | Owning domain state |
| Stores | `src/stores/` | Cross-component UI state | The document; engine singletons |
| Composables | `src/composables/` | Reusable composition-API behavior | Engine knowledge |
| Input | `src/input/` | Shortcuts, keymap, platform quirks | Vue |
| Feature starters & math | `src/features/` | Tool starters, mirrored feature math, feature helpers | Kernel calls |
| Sketch / params | `src/sketch/`, `src/params/` | Sketch mode + solver, parameter expressions | — |
| i18n | `src/i18n/` | Translations, `t()` | — |
| Document schema | `crates/fundacad-core/` | serde schema, parameters, ids, colours, pattern/region algorithms | The kernel |
| Geometry engine | `crates/fundacad-geom/` | Timeline replay, feature handlers, selectors, mesh, import/export, caches, plugin host | UI, OS |
| Engine worker | `crates/fundacad-engine/` | Op dispatch, job lock, cancel, watchdog, transports | Geometry decisions |
| Wire frames | `crates/fundacad-protocol/` | Envelope, binary frames, chunking, stdio framing | Semantics of ops |
| File format | `crates/fundacad-format/` | `.funda`/`.fundab` containers, readers/writers | Document migrations |
| MCP server | `crates/fundacad-mcp/` | Assistant-facing tools over the engine | New engine semantics |
| CLI | `crates/fundacad-cli/` | Headless rebuild/export/inspect, golden checks | — |
| App shell | `src-tauri/` | Supervisor, Tauri commands, native OS, container, recovery | Geometry |

## Frontend

### Composition root and wiring

`src/app/engine.ts` builds the `Viewport`, the `DocumentStore`, the `SketchOverlay`,
`SketchMode` and every tool once, onto one `Engine` record; there is no service
locator. Extend it following its own three shapes:

- Tools and modes take what they use in their constructor
  (`new MoveTool(viewport, store)`); a circular dependency is a late-bound function
  (`toolBusy: () => e.toolBusy()`).
- Behavior spread over the engine is a factory taking the engine and returning
  functions (`createToolBusy(e)`, `createFeatureStarters({...})`,
  `installViewportWiring(e)`).
- Components get the engine only through `useEngine()`
  (`src/app/engineKey.ts`), which is provided `markRaw` in `src/main.ts`. Never
  store the engine or its parts in a component, a store, or module state.

New cross-cutting behavior (an action, a wiring concern, a bridge channel) goes in
`src/app/` as a small focused module beside its siblings
(`selection.ts`, `documentActions.ts`, `toolBusy.ts` are the model). New document
mutations go on `DocumentStore`, not in components.

### The reactivity bridge (do not break it)

- The engine is provided to Vue with `markRaw`, and the document must never become
  a reactive proxy: undo runs `structuredClone` (throws on a Proxy) and the delta
  protocol diffs features by identity. `src/app/docBridge.ts` throws in dev if a
  Proxy reaches `CadDocument`.
- The bridge exposes one version counter per store channel
  (`docVersion`, `buildVersion`, `editPreviewVersion`, `metaVersion`, plus
  `busy`/`ops` shallow refs). Components read state through
  `src/app/useDoc.ts`: `useDocValue`, `useBuildValue`, `useMetaValue` — the only
  sanctioned reactive reads of `store.document`/`store.buildState`. Read the
  version first, then the data, exactly as those helpers do.
- Imperative engine calls (`engine.viewport`, `engine.store` methods) are fine
  anywhere; the boundary is about *reactive* reads.
- `src/document/`, `src/geometry/`, `src/input/`, `src/lib/`, `src/params/` import
  no Vue at all — that is why the bridge exists. Do not add one.

### Where state lives

| Kind of state | Owner |
|---|---|
| The document and anything saved with it, undoable | `DocumentStore` (`src/document/store.ts`) |
| Display-only overlays (visibility, names, palette/body colors, materials, elements) | `DocumentStore` side-maps — never inside the `document` sent to the engine |
| One viewport's view (selection, clip, lights, render mode) | `Viewport` |
| A user preference | a settings module read via `storedSetting` |
| A cache keyed by what it describes | module level, bounded with `LruCache` (`src/lib/lruCache.ts`) |
| UI state shared between components | a Pinia store (`src/stores/`) |

Pinia stores carry UI state: primitives and ids by default. A non-primitive
(a component, a callback, a request with `resolve`, a Three.js object) goes in
behind `markRaw` — `stores/dialogs.ts`, `stores/toasts.ts`,
`stores/sketchAnnotations.ts` are the pattern. The document is never store state.

A module-level `let` is acceptable only for preferences, caches, and UI session
state. Anything tied to a document or viewport lifetime belongs to that object;
register per-session listeners and three.js objects in a `Disposer`
(`src/lib/disposer.ts`).

Display-only state must never change geometry: organising a model (elements) or
repainting it (materials, palette) may not alter what the engine builds. Only
parameters, features, `bodyVisibility` and `bodyIds` ride the wire
(`src/geometry/client.ts`); everything display-only is threaded explicitly
(`exportWith`'s palette) or kept in side-maps. Display changes the store does not
emit go through an explicit tick bump (the browser store's `viewTick`), never by
sneaking into the document.

### Components, helpers, and UI rules

- `src/components/ui/`: a reusable control (button, dialog, list). Build on it
  before inventing markup; style only with tokens from `src/styles/_tokens.scss`
  (no raw colors, no invented token names) per `docs/DESIGN.md`, guarded by
  `tests/ui/designSpec.test.ts`.
- `src/components/shell/`: a floating workspace card; `overlays/`: dialogs and
  panels; `home/`: the start screen. A new card is an existing glass class, not a
  new look.
- `src/ui/`: pure helpers, unit-tested without a DOM —
  `ui/browserTree.ts` opens with exactly that contract. A module that a headless
  test imports must not gain a top-level `vue` import (the exceptions,
  `ui/contextMenus.ts` and friends, are component-adjacent by design). Shared menu
  builders (`ui/browserTree.ts`'s `materialMenu`) are reused by every surface that
  shows them, so they cannot drift; `ui/menu.ts`'s `MenuItem` thunks
  (`label`/`disabled`/`checked`) are re-evaluated at open time.
- `src/input/shortcuts.ts` is the single source of truth for keyboard shortcuts;
  the keymap dispatcher, the command palette and the `?` HUD all read it. Never
  add a second table.
- Text is `t()` from `src/i18n/`; icons are names from `ui/icons.ts`, not
  characters.
- `src/features/`: tool starters live in `featureStarters.ts` (factory over the
  engine); algorithms with a Rust twin live beside `patternMath.ts`/`mirrorMath.ts`
  (see "Mirrored algorithms"); a feature's panel UI is not a reason to touch math.

## Rust crates

| Change | Where |
|---|---|
| New/changed document field or feature type | `crates/fundacad-core/src/schema/` **and** `src/types.ts` (serde names must match), plus the lockstep below |
| Geometry of a feature (replay behavior) | `crates/fundacad-geom/src/features/` handler, wired in `features/mod.rs` |
| Selector evaluation | `crates/fundacad-geom/src/select/` (schema-level selector *data* stays in `core/src/schema/selector.rs`) |
| New engine op | dispatch in `crates/fundacad-engine/src/lib.rs`, job in `fundacad-geom`, frames in `fundacad-protocol` if needed, consumer in `src/geometry/client.ts`, and `docs/PROTOCOL.md` in the same commit |
| Wire-shape change | `crates/fundacad-protocol/` + its TS mirror in `src/geometry/client.ts` (limits like `MAX_MESSAGE_BYTES` are mirrored on both sides) |
| File container / blob layout | `crates/fundacad-format/` (never geometry, never Tauri) |
| Assistant-facing tool | `crates/fundacad-mcp/src/tools/…`, calling existing engine ops |
| Headless automation | `crates/fundacad-cli/` |
| Cache-invalidating geometry change | `GEOMETRY_VERSION` in `crates/fundacad-geom/src/cache/keys.rs` + the golden rules in `docs/ENGINE.md` §5.1 |

**Schema lockstep.** `crates/fundacad-core/tests/registry.rs` fails unless
`Feature::KNOWN` equals `CORE_FEATURE_TYPES` in `src/types.ts` and
`DOCUMENT_VERSION` (`core/src/schema/mod.rs`) equals `FORMAT_VERSION`
(`src/document/migrate.ts`). Document *content* migrations are the frontend's job
(`src/document/migrate.ts`, shape-guarded and idempotent); `fundacad-format` owns
containers only, and `fundacad-mcp`'s stamp (`src/model.rs`) must never run ahead
of the app's migrations.

**Mirrored algorithms.** Pattern expansion and region detection exist as
independent TS and Rust implementations (`src/features/patternMath.ts`,
`src/sketch/pattern.ts` ↔ `fundacad-core`), held together by the shared JSON under
`tests/vectors/`. Change both sides in one commit and extend the vector file, or
preview silently diverges from build.

## Tauri shell and native integrations

A new OS capability (a device, a dialog flow, a platform integration) is a module
in `src-tauri/src/` plus a Tauri command registered in `lib.rs`, called from the
frontend through `invoke`. `lib.rs` registers `tauri-plugin-single-instance`
*first* — keep that order. Engine traffic goes only through the supervisor/relay in
`src-tauri/src/engine.rs` (`engine_request`/`engine_cancel`); the webview never
opens a socket to the engine, and the CSP `connect-src` is pinned by
`tests/security/csp.test.ts` — never widen it. Session/port secrets go through
`session_file.rs`. OS code never goes into `fundacad-core` (no kernel, no OS) or
the frontend.

## Plugins and contributions

`src/plugins/contrib.ts` is the only way anything optional adds to the app, and
`contribute()` returns its own unregister function. Menus, ribbon groups, browser
sections, overlays, settings, feature UI metadata, icons, paints, materials and
input bindings all go through it; host code consumes the registry and re-reads on
`onContribChange`. Do not add a parallel registration path.

- A built-in capability ships inside the app but loads only when enabled, behind a
  dynamic import; a test fails if core reaches one statically. Never import one at
  top level.
- Grants are a closed vocabulary in `src/plugins/manifest.ts`; an unknown grant is
  refused at parse. Plugin permissions and their reasoning live in the plugin's own
  `README.md`.
- Plugin geometry is a WebAssembly component built from
  `plugins/<id>/geometry-rs/` (its own wasm32 workspace), declared by the
  manifest's `geometryWasm`/`featureTypes`/`exporters`/`shapeGenerators` keys and
  run by the sandboxed host in `fundacad-geom` (WIT:
  `crates/fundacad-geom/wit/plugin.wit`). The host API is generic — the engine
  knows nothing of fasteners, textures or printers.
- A plugin's `features` contribution describes presentation and editing; it does
  not add native geometry. Core feature types require the schema path above.

## Dependency direction

- `components/*` → `app` (via `useEngine`) → `document`/`geometry`/`viewport`;
  `ui` helpers are consumed by components and app, and must not import them back.
- `document` → `geometry` (rebuild calls) → `transport`; never the reverse, and
  neither touches `viewport` scene objects (the bridge routes build state to it).
- Rust: `engine` and `geom` depend on `protocol`; `geom`, `cli`, `mcp` and
  `src-tauri` depend on `core`; `format` is used by the engine, CLI and app and
  knows nothing else. `core` depends on nothing geometric.
- The only frontend↔Rust contracts are the wire (`docs/PROTOCOL.md`), the serde
  names in `src/types.ts`, the shared vectors, and the goldens. Keep each in step.

## Tests

| The change is… | Test goes… | Following… |
|---|---|---|
| A pure helper/transform (no DOM) | `tests/<area>/*.test.ts` (Node project) | `tests/ui/browserTree.test.ts` |
| A component/composable needing DOM | `tests/<area>/*.spec.ts` (happy-dom project) | an existing spec's mount/mock setup |
| Layout or real user behavior | `tools/harness/tests/browser/` (pytest, `-m smoke` for CI) | `tests/conftest.py` `Session` fixture |
| A one-off benchmark or leak probe | `e2e/*.cjs` (not CI-gated) | `e2e/browser_tree_perf.cjs`, `e2e/memory_e2e.cjs` |
| Shared TS↔Rust behavior | `tests/vectors/*.json` + both consumers | `tests/params/vectors.test.ts`, `crates/fundacad-core/tests/shared_vectors.rs` |
| Engine geometry output | `tests/golden/` via `fundacad-engine golden-check` | an existing `.golden.json` corpus |
| Rust crate logic | inline `#[cfg(test)]` or `crates/<crate>/tests/` | `crates/fundacad-engine/tests/unit/` |
| App shell / container seam | `src-tauri/tests/` (`cd src-tauri && cargo test --tests`) | `src-tauri/tests/container_seam.rs` |
| Security/policy/release rules | `tests/security/` or `tests/build/` | `tests/security/csp.test.ts` |
| Plugin geometry | that plugin's `geometry-rs` crate (own workspace) | its local vectors/corpus |

Vitest projects split by suffix: `*.test.ts` is Node/headless, `*.spec.ts` is
Vue/happy-dom (`vitest.config.ts`). happy-dom has no layout, so measurement
behavior goes to the harness, not a spec. Golden changes need the
version-bump ritual in `docs/ENGINE.md` §5.1.

## Extending vs creating a new module

Extend the existing module when the behavior is a variation of what it already
owns: a case in a builder, a field in a schema, a handler beside its siblings, a
menu builder beside `materialMenu`, a channel on the store. The module usually
already has the consumers.

Create a new module when the code has a different owner or lifetime than anything
nearby: a new headless-tested helper (in `src/ui/`, with its test), a new tool,
a genuinely new kind of UI state (a new store), a new app-level wiring concern
(in `src/app/`), a new op or handler on the Rust side. One responsibility per
module; place it in the folder whose table row above it matches, with the same
header-comment style as its neighbours.

Never create: a second shortcut table, a parallel plugin registry, a `utils`
dumping ground, a second state owner for document state, or a copy of the
viewport/document for testing purposes (headless tests target the real modules).

## Placement mistakes (with the paths that prove the rule)

- Kernel math in `src/` or `src-tauri/` — geometry belongs only in
  `crates/fundacad-geom/` (ARCHITECTURE invariant 1).
- Referencing geometry by topology index instead of a selector
  (`fundacad-geom/src/select/`, selectors in `core/src/schema/selector.rs`).
- Reading `store.document` reactively outside `src/app/useDoc.ts`, or letting a
  Proxy reach it — `src/app/docBridge.ts` throws on purpose.
- Putting document state in a Pinia store or a module `let`, or storing engine
  objects in a store without `markRaw` (`stores/dialogs.ts` documents why).
- Letting display-only state change geometry or enter the engine `document`
  (elements/materials are side-maps in `src/document/store.ts`).
- A Vue import in `src/document/`, `src/geometry/`, `src/input/`, `src/lib/`,
  `src/params/`, or in a `src/ui/` module a headless test imports.
- A second shortcut table (`src/input/shortcuts.ts` is the one).
- Raw colors or invented tokens instead of `src/styles/_tokens.scss`
  (`docs/DESIGN.md` §2).
- A static import of an optional built-in capability (dynamic import is
  test-enforced).
- Changing one side of a mirrored algorithm without the other
  (`tests/vectors/` exists to catch it).
- A Tauri command or OS capability outside `src-tauri/src/` + `lib.rs`
  registration, or geometry knowledge inside `fundacad-core`.
- A wire change without `docs/PROTOCOL.md` and the TS mirror in the same commit.

## When a change spans areas

Ask, in order:

1. **Does it change what saves/loads?** → schema path: `fundacad-core/src/schema/`
   + `src/types.ts` + `src/document/migrate.ts` (version lockstep) + engine
   handler + TS starter/UI, and `tests/vectors/` if mirrored.
2. **Does it change the wire?** → `fundacad-protocol` + `fundacad-engine` +
   `src/geometry/client.ts` + `docs/PROTOCOL.md` in the same commit.
3. **Does the kernel need to compute it?** → `fundacad-geom` handler; the frontend
   gets the result via an op reply, never by reimplementing.
4. **Is it appearance only?** → frontend display path: side-maps + component +
   `src/ui` helper + `docs/DESIGN.md` rules; nothing crosses the wire.
5. **Does the OS need to do it?** → `src-tauri/src/` module + `lib.rs` command.
6. **Does an assistant or plugin drive it?** → `fundacad-mcp` tool or a
   `src/plugins/contrib.ts` contribution; never a bespoke channel.

A change that answers "yes" to more than one walks both paths in one commit, with
the shared tests above updated together.
