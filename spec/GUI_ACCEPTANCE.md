# GUI Acceptance

Trailgen's executable GUI contract lives in `trailgen-acceptance`. Each
scenario drives an optimized product binary through native X11 input, uses a
one-way observation only for targeting and synchronization, and reaches a
durable or rendered oracle before passing. Tests never call product internals.

## Standing Stories

1. **Discover and keep.** Create a project, draw a map area, acquire local OSM,
   USGS, and terrain fixtures; switch class → formal/informal → terrain colors
   while rendered line cadence remains fixed; Alt-click a coordinate probe,
   explicitly arm and place a trailhead,
   open Settings with `F2`, set and explain Base Pace, lasso a search boundary, set moving-time bounds
   and a lower-limb-load target,
   start with Enter, observe eager candidate promotion, and save. Open the
   generated command guide with `F1`, prove its rendered presentation and modal
   key isolation, then traverse inspector panels in both directions. Add Brooklyn
   from civic-area completion without moving the camera, observe its prepared
   boundary, explicitly fit it, and recover it offline. In a host-GPU
   continuation, draw a second map area with immediate feedback, retain the
   prior basemap through acquisition and installation, resize the area by its
   typed corner handle, refresh without unloading the saved trail or focused
   view, then invalidate the corpus recipe and recover both areas, the trail,
   and the color projection offline. Reopen the kept design in the editor on
   two launches: its walk must agree and the second must reuse the receipt.
   Base Pace must reach strict XDG configuration and survive restart. No
   intervening witness may report zero presented basemap tiles. The neutral
   restart must not paint the retained Finder trailhead pin.
2. **Refine deliberately.** Open a saved trail without moving the inspector,
   rename it, drag a support onto another branch, prove recomputation occurs
   after release, verify the native window title, undo, redo, prove Escape
   cannot discard, explicitly discard with `Alt+Delete` without disk mutation,
   repeat, save, reject unconfirmed deletion, and recover the changed geometry
   after restart.
3. **Compare without lag.** Generate twelve alternatives on a dense graph, pan
   during search and after promotion, zoom across detail, enforce host cadence
   distributions, focus and return to the settled viewport, warm-revise
   parameters, arm a search boundary without camera travel, require and forbid
   segments with undo and redo, stop without discarding promoted results, then
   save a candidate.
4. **Draw from nothing.** Enter the manual editor without search, place a
   partial-edge support, prove Trail Finder is permanently exposed while New
   and Delete are caged during Edit, prove Escape cannot discard while
   `Alt+Delete` can, undo and redo, toggle a pin's coordinate callout,
   place an unreachable pin and prove its fault is painted at that pin without
   erasing the last valid route, Shift-delete a middle support and prove
   successor renumbering, restore it, restart before saving and recover the
   exact unfinished design, close and reverse a loop, exercise the elevation
   reticle, reject torn editor/focus presentation during save, export through
   the saved-row `➚` target, parse the resulting GPX through the production
   route reader, latch its saved-row eye onto the map without entering Focus,
   retain that overlay beneath Edit, and recover the loop after restart.
5. **Work while preparing.** Open the real workbench while graph armament is
   deliberately stalled, prove its living wait is a thin bottom-centered map
   plaque and the map retains HRRR's uniform outer berth, edit and durably
   persist the search recipe, reject a
   graph-dependent search, focus and rename a saved trail, pan the map, then
   prove armament publication preserves the focus, profile, camera, library,
   and intervening edits.

The provider server, basemap, terrain, small graph, and dense graph are local,
deterministic fixtures. Network denial is universal. The discovery story
exercises ordinary provider clients against a filesystem Unix socket visible
only inside the disposable `/test` tree.

## Evidence Law

Every consequential step has three separate facts:

1. a native X11 gesture through typed `Story<Observation>` porcelain;
2. a later, frame-coherent observation used only to release the wait;
3. an external oracle such as private project state, pixels, process state, or
   a later cold start.

Temporal eligibility is not causation. A witness route signature may fence a
durable-geometry assertion; it cannot satisfy that assertion.

Before the first injected input, each story verifies
`trailgen-contract::UI_FINGERPRINT`. GUI and acceptance consume the same Target
and wire-state enums. Dynamic Targets such as `Support(1)` and
`SavedVisibility(0)` and `SavedExport(0)` are values, not raw
string construction.

The standard witness is one launch-sealed, length-framed semantic journal.
`Probe` walks complete records in order and keeps the newest locally, so brief
states survive polling and no atomic snapshot can disagree with the journal.
An asynchronous publisher keeps serialization and filesystem I/O off the UI
thread.
The observational binary receives a confined deterministic export destination
instead of opening a native chooser; the gesture, saved-trail selection,
worker, serializer, publication, and external file oracle remain the product
path.

Production motion remains enabled in acceptance builds. Exact whole-frame
equality and pixel quiescence are therefore invalid readiness oracles: water,
loading rafts, carets, and lawful ambient animation may keep changing after the
requested state is ready. Synchronize through a presented semantic predicate,
then judge a bounded region with a tolerant feature or change predicate, or use
a durable external effect. A test of animation itself proves change inside the
named animated Target; no ordinary story waits for the application to become
still.

## Timing Classes

Functional stories run under pinned software graphics with
`ReactionBudget::functional`. This is a bounded progress contract, not a
latency verdict.

The discovery area-lifecycle continuation and comparison story run against host
graphics. Their `ReactionBudget::performance` assertions measure from the
result-triggering input through completed product work or the surface-present
call. The area story separately fences capturable X11 pixels before adjudicating
retained ink; surface submission does not claim compositor scanout.
`FrameProbe` and `CadenceBudget` govern sustained pan and zoom. No timeout or
instrumentation multiplier may dilate a production threshold.

## Execution

`scripts/test-gui` first builds the ordinary uninstrumented release binary and
the acceptance driver, then proves that the product launches to nontrivial
pixels, a second launch exits quietly with the original window still the only
Trailgen window, and `saved` runs while that window is open. It next builds the
observational feature and runs each story independently, so one failure has a
named scenario and bounded residue. The host-performance story runs last,
after all compilation and deterministic software-graphics stories, so build
load cannot counterfeit product frame
cost.

```console
scripts/test-gui
```

`TRAILGEN_ACCEPTANCE_ARTIFACTS` selects a persistent sink for logs, witness and
frame journals, captures, diagnostics, and explicitly retained private files.
All private-file oracles use confined `Testbed` operations that reject
application-created symlinks.

## Showcase

The showcase is Trailgen's presentation take, outside the suite and never a
verdict. `trailgen-acceptance --stills DIR` develops its stills, including the
portfolio `frontispiece`; `--film DIR` also records `DIR/trailgen-showcase.mp4`
with its event trace. Both print every published artifact. The score finds
loops from Lake Skannatati, pulls the best over Black Rock Mountain and keeps
it, compares its rivals, and reopens the kept loop, under host graphics and
the Large type tier.

Its specimen is the Harriman · Bear Mountain project. The first run of a recipe
forges it in a testbed of its own by drawing the parks' map area through
ordinary acquisition, then seals the project tree under
the kernel's specimen cache, named by a digest of the
recipe, the UI contract, the product's durable formats, and its version; later
takes copy it private rather than re-query public providers. Forges lock their
staging directories, so concurrent forges are safe and abandoned ones are swept.
Forge and take both run with host networking, which the kernel grants whole:
the forge needs every provider, and a take uses it only to fetch roaming
basemap tiles beyond the area that the operator's disposable tile cache lacks.
The take presents in the kernel's portfolio framing. Each still first withdraws
the pointer and awaits the witnessed `painted` fact, a settled camera with
every visible basemap cell at its own detail and relief settled, before the
kernel's own rest.

## Platform Doctrine

X11 owns the complete release-tested GUI vertical: private display authority,
native input, capture, surface-present fencing, performance evidence, and
failure artifacts end to end. Wayland owns an isolated release gate for native
launch, first presentation, the typed semantic witness, and nonblack compositor
capture; it does not counterfeit X11's full interaction or cadence evidence.
macOS and Windows prove native launch through the same witness contract and the
install/uninstall lifecycle of their packaged artifacts.

No Trailgen test may reintroduce checked-in xdotool choreography or touch the
live desktop. Missing kernel capabilities are recorded as design defects. The
present frontier is:

- native folder-picker cancellation;
- roaming-vector cache fill, offline restart, and provider refresh;
- contour disclosure and cross-scale label stability;
- saved-library hover preview and destructive deletion;
- multi-window/dialog, tray, clipboard/IME, and window move/resize support;
- AccessKit selectors that can replace ordinary hand-authored targets.
