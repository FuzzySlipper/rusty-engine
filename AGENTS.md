# Rusty Engine downstream guidance

## Direction and ownership

Rusty Engine's current downstream lane is ordinary C#. CoreCLR through the
packaged SDK and `rusty dev` is the normal development path; NativeAOT is a
separate fidelity/release path. The paired
proving product is `/home/agent/dev/rusty-dagger`.

> The product decides. The Engine guarantees.

- A C# product owns application and game logic, authoritative product state,
  orchestration, content meaning, and product policy.
- Rust owns reusable Engine mechanisms: lifecycle and host integration, input
  delivery, rendering and presentation infrastructure, spatial mechanisms,
  resources/content, persistence primitives, diagnostics, and other named
  Engine services.
- This is not a language-authority contest. C# is expected to carry substantial
  application authority; Engine mechanisms stay upstream so products do not
  recreate fragile infrastructure.
- Product code is trusted first-party code. Do not add JSON protocols,
  generic dispatch, registries, compatibility negotiation, permission systems,
  or hostile-input ceremony to protect Engine from the product.

Read [the architecture overview](docs/architecture.md) and
[the C# SDK guide](docs/csharp-sdk.md) before changing this boundary.

## Keeping mechanisms small

- A mechanism earns its place with a concrete failure or required behavior,
  the smallest remedy for it, and a reason its cost fits how often it runs.
  Existing code, documentation or tests alone are not that reason. Remove or
  rewrite tests whose purpose goes with a mechanism.
- To find out whether a mechanism is needed, start by removing it.
  Over-removal in a bounded experiment is acceptable; add back the smallest
  thing an observed failure requires.
- Keep product/Engine ownership, ABI layout, pointer lifetime and resource
  ownership correct. These do not require a particular transaction, copying,
  lease, validation or recovery design.
- Validation, hashing and integrity checks (SHA-256 re-verification, schema
  re-validation, duplicate guards, defensive bounds) spread and accumulate
  until they strangle performance. Add one only when you are very sure a
  concrete failure needs it and its cost fits how often it runs. Trust
  identities the Engine or SDK already computed (a staged inventory's SHA-256
  is not recomputed on bundle open). This holds even when a task, a plan or
  Patch appears to ask for a check: double-check that it is really needed, and
  ask before adding it if the reason is not concrete.
- All Engine and product runtime content is trusted; validation belongs at a
  build, export, pack or tool boundary, never in the running app. A check on
  trusted content warns (through the runtime diagnostics) and goes on. It
  refuses only where going on would crash or corrupt memory: an
  out-of-bounds index, an ABI or layout violation, a use of a freed resource.
- Never pick a kind from a body's first bytes. The kind comes from what
  declares it: the API the product called, a glTF `mimeType`, a manifest or
  catalog field, a file extension, the store or layout the Engine wrote.
- No hash exists to make a name. Take an identity the Engine or SDK already
  computed as written; give a resource the Engine makes at runtime a plain
  unique name, not a digest of anything. The tool that stages or packs
  content states identities, and the running product never hashes a content
  body; bytes a product supplies at runtime get a counted id and no digest.

## Den and missing capabilities

- Engine project: `rusty-engine`. Resolve current Den guidance before
  substantial work; the current task overrides stale documentation and
  superseded downstream-language or authoring assumptions.
- Den owns live task status and dependencies. If it is unreachable, report the
  failed operation; do not invent task records or infer dependency completion.
  Continue work whose scope and authority are already established. Pause only
  decisions or actions that depend on unavailable Den information. This is the
  project exception approved by Patch to a blanket Den-unavailable stop rule.
- If a needed mechanism is not expressible through the generated API, identify
  the exact upstream capability, file or link the owning request when
  authorized, and stop downstream substitution. If the owning Engine change is
  already authorized, implement it upstream and continue the dependent work.
  Otherwise report the blocked behavior and stop at that boundary. Do not
  recreate Engine-owned mechanisms in C#, TypeScript, or browser product code
  merely to complete a task.
- Classify downstream blockers as a new Engine mechanism, missing composition
  primitive or binding, unnecessary restriction/fail-closed behavior,
  lifecycle/reconciliation deficiency, convenience/helper, or
  documentation/discoverability gap. Use the composition and failure guidance
  in [architecture source owners](docs/architecture.md#source-owners) to choose
  the owning change. Repeated restriction or recovery requests are feedback
  about the boundary, not automatically reasons for another feature-shaped API.

## Generated C# boundary

- `rust/crates/csharp-engine-abi` is the sole ABI declaration source.
  `rust/crates/csharp-engine-services` implements named Engine bridges.
  `rust/crates/csharp-product-core` owns the bound product: admission, input,
  call settlement, gameplay time, receipts and publication, the same on every
  host. `rust/crates/csharp-product-runtime` is the desktop host around it:
  the loaders, the process, and the outputs (renderer, sound, window,
  captures, inspection). A browser host is a second driver of the core
  (`web/`), never a second copy of its decisions.
- The current `scripts/generate-csharp-native-bindings.sh` runs pinned cbindgen
  and ClangSharp, generating the header plus raw and safe C# inputs under ignored
  `obj/Generated` paths. Generated files are never edited or checked in.
- `csharp/Rusty.Engine` is the public safe service/value surface and compiles
  the internal interop, service implementations and product bridge;
  `csharp/Rusty.Engine.ProductGenerator` generates each product's small safe
  CoreCLR/NativeAOT bind export and debug catalog. Ordinary products
  consume the immutable SDK package and must not handwrite P/Invoke, exported
  entrypoints, unsafe native calls, parallel declarations, or checked
  composition projects.
- A matching runtime pack owns the Rust host, its renderer and the browser
  shell; the matching desktop pack adds the native window host, with Servo
  and Chromium as its UI engines, and Chromium's runtime. `rusty dev` stages the loose Product bundle and uses CoreCLR.
  Products do not copy Engine browser assets or invoke Cargo to host
  themselves.
- Engine source use must be an explicit contributor override. Never teach
  adjacent-checkout discovery as ordinary downstream setup.
- Add coherent named Engine capabilities to the Rust function table and the
  generator path. Do not create method-name dispatch, reflection, plugin
  registries, or a task-specific callback list.
- The boundary handles actual ABI/lifetime concerns only: layout,
  pointer/length coherence, valid ownership of retained data, no unwind across
  ABI, and exact release of owned resources. Copy only when the chosen lifetime
  requires it. Service checks need a concrete behavior or representation reason.

## Rendering and TypeScript

The Engine keeps one committed description of what is shown. Products
publish facts into it through named services, each retained and revisioned,
so an unchanged fact is never sent again. The Engine alone realizes that
description, and everything that shows or inspects the scene is a reading of
it: the stream, the window, a tool capture, a snapshot, an offline render, an
inspection view. A reading never changes the description and costs nothing
while nothing consumes it. Every frame names the step and presentation time
it drew. Nothing downstream holds a second description of the scene, and no
tool does either; tools are readings hosted beside the running game. How the
description is realized is the Engine's choice per adapter; a product selects
options, options coexist, and an option is accepted when it draws correctly,
refuses cleanly where it cannot run, and reports its cost.

Mechanisms and features are different things under "Keeping mechanisms
small" above: a mechanism is infrastructure, a protocol or a check, removed
by default; a feature is an option a product picks, allowed to coexist with
the others. The rules below follow from the premise.

- Engine owns renderer resources, retained handles, frame construction,
  backend realization, canvas ownership, and renderer lifecycle.
- C# publishes product facts through named Engine APIs. It must not build a
  second renderer, retained-frame implementation, resource loader, canvas, or
  browser-rendering substitute.
- Customising how things look through shaders is product work, not a second
  renderer. Common needs grow the Engine's standard shader through core
  requests. A product with an unusual look may feature-compile the standard
  shader or supply its own WGSL through the Engine's material and shader
  mechanism, and the Engine still owns pipelines, resources and frame
  construction.
- Renderer pipeline features (ambient occlusion, shadow quality, tone mapping
  and the like) are opt-in options a product selects, not mechanisms that each
  prove themselves against the path they would replace. Several paths may
  coexist and improve incrementally as products need them. A feature stays
  when it draws correctly, runs or refuses cleanly on every supported adapter
  and reports its cost; a product's current scenes not showing it is tuning,
  not a reason to remove it. Products choose features; the Engine chooses how
  each is implemented.
- Renderer features are GPU features. A software adapter (llvmpipe, WARP;
  `Gpu::is_software`) must start, draw what it draws correctly and refuse
  expensive features cleanly through the settings readout; it is not a target
  for look or cost, and a heavy new feature may refuse there by default.
  Look and cost are verified on real GPUs
  ([GPU verification](docs/verification.md#gpu-verification)); llvmpipe
  timings in docs are information, never an acceptance gate.
- TypeScript may own DOM UI, accessibility, and explicit Engine host/backend
  implementation. Downstream TypeScript must never render non-UI game elements
  or acquire application/gameplay state.

## C# product style

The following are product-facing recommendations, not an unimplemented Engine
module framework. See [C# product style](docs/csharp-product-style.md) for the
full guide.

- Organize code by gameplay domain, with one clear mutable state owner for each
  domain. Keep systems thin: **Read → Decide → Apply → Publish**.
- Games ship as desktop apps. Game UI (HUD, inventories, menus, dialogue)
  keeps to the [green path](docs/csharp-product-style.md#game-ui-and-diagnostic-ui)
  and is checked in `rusty dev --output window` before it is called done.
  Diagnostic UI (debug, tuning, inspection, test controls) may use any
  browser feature and may be exercised only in a browser.
- Use views, requests, receipts, and facts when a boundary benefits from an
  explicit typed contract; do not introduce a bus or framework where a direct
  method is clearer.
- Use Engine-provided update facts, input, and random services for gameplay
  behavior. Do not retain native pointers, create a second loop, or depend on
  browser state for game meaning.
- Prefer file-scoped namespaces, nullable reference types, `internal` and
  `sealed` defaults, records/value types for small immutable data, and explicit
  composition. Keep unsafe/PInvoke out of ordinary product projects.
- Products build and run on Windows and Linux. A UI build command, `Exec` or
  README step before `rusty dev` runs under both `cmd.exe` and `/bin/sh`: one
  `npm`/`pnpm`/`node` invocation, MSBuild `Copy` for files, no `bash` or shell
  utilities. Linux-only tooling stays off that path and is named as such.
- Never bury numeric or string tuning/identities in behavior. At minimum give a
  local value a named `const` or `static readonly` declaration; prefer typed
  definitions or product-owned configuration adapters for values that need
  tuning. Avoid a giant global constants dump unless a value is genuinely
  cross-domain.

## World interaction and agent testing

For containers, doors and other world-use targets, start with
[shared interaction and aim assistance](docs/controller-interaction.md).
Use the SDK `WorldInteraction` / `InteractionFocus` and expose
`InteractionDebugModule` in the existing generated debug catalog. Human use and
assisted `interaction.use <id> <revision>` must call the same product action.
Before repeatedly hunting for a tiny screen target, inspect `interaction.help`
and `interaction.inspect`; move normally for reach/visibility, use the reported
identity, then verify the resulting UI. Target-ID use is explicit assistance,
not evidence that physical picking works. Keep product action rules downstream.

## Work and evidence

- Add capabilities as coherent Engine service families. An identified or
  already-running downstream consumer is not a prerequisite for an authorized
  Engine feature. Use Engine fixtures to prove capabilities while product work
  is ongoing; implement requested missing mechanisms rather than substituting
  a documentation-only position. Document existing capabilities after verifying
  their actual coverage. The generated surface is not a claim that every Rust
  source API is available in C#.
- Report a short milestone before expensive integration: goal advanced,
  necessary surfaces, proof scaffolding, drift/unsupported boundary, and any
  upstream request.
- Tests are evidence, not the deliverable. Run generation, focused compilation,
  CoreCLR staging, NativeAOT publish, or a direct exercise only when it answers the task's
  actual question. Do not chase old documentation, provider-wide, browser,
  packaging, security, conformance, or downstream-Rust gates without a task
  requirement.
- When Engine and a downstream product advance together, do not leave the
  product on an older known-good pair after Engine advances. Update it to the
  exact current pair before completion; if that pair has not been produced,
  leave the downstream failure visible and report it rather than pinning back.
- Preserve unrelated work and follow the task's branch and promotion
  instructions.
- Run products with `rusty dev` or `rusty dev start --label <who>` and leave
  out `--port`. Find hosts with `rusty dev list` and stop them with
  `rusty dev stop <id|port>`. Never kill `rusty` or `rusty-product-host`
  processes by name: other sessions on the machine own them. Unused sessions
  stop themselves after 30 minutes; keep a long-running one with `--keep`.
- `.runtime/` in any checkout is disposable test state, saves included. Don't
  preserve or migrate it across pair updates. Copy a save that must survive
  into a committed fixture or your evidence location and load it from there
  ([development state](docs/csharp-sdk.md#development-state-is-disposable)).
- Build output is disposable and the disk is shared. Remove a worktree you
  created (`git worktree remove`, which takes its `target/`) once its commits
  are pushed and its task is submitted, and start review fixes from a fresh
  one. Keep extra `CARGO_TARGET_DIR`s (stable clippy, A/B builds) under that
  worktree's own `target/`, never in the main checkout, so they go with it.

### Playtest warning deltas

- Use `scripts/capture-playtest-warning-delta.mjs` for report-only warning
  capture on required browser exercises when its Engine host is available. A
  new warning must be understood and fixed, or linked to the exact owning
  Engine or product task before making a clean claim. A linked, recoverable,
  nonfatal warning may coexist with completion when acceptance remains valid.
- Do not demand absolute zero historical warnings. Terminal, safety-critical,
  or unknown-provenance diagnostics, and missing, lagged, dropped, or failed
  capture, block a clean claim. An explicitly compatible baseline is required
  for a delta; no baseline is report-only and comparison remains unavailable.
- Missing or failed capture prevents claiming a clean warning delta; it does not
  block unrelated task completion or require new capture infrastructure. Report
  the evidence limit. Actual errors and warnings that break task acceptance
  still need resolution.
- Any allowlist is narrowly scoped, owned, reasoned, linked, and expiring; it
  is never a blanket permission to ignore errors. Clippy's warnings-as-errors
  policy is separate and must not be weakened incidentally. Do not blanket
  continue past compiler errors, ABI failures, or explicit Error/Fatal findings.

## Documentation

The intentionally small documentation set is rooted in current source, not in
the superseded corpus preserved in Git history. Keep it concise and truthful;
use history as donor material only. Start at [docs/README.md](docs/README.md).

The repository describes current state only. Task evidence, reviews,
measurements and campaign history do not stay in the repo: delete a page once
it only records history, and move anything worth keeping to a Den document or
board post. Pair migration notes go in the commit message
([how](docs/csharp-distribution.md)).

Patch reads what the Engine can do in den-wiki, under `wiki/rusty-engine`. When
a change a game's author would notice is on main, add its line to `changes.md`
there and update its feature's page, as part of finishing the task.
