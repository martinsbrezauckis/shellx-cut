# ShellX Cut / ShellX Motion Boundary

ShellX Motion edits and renders motion packages. ShellX Cut places the result
on the timeline, manages project assets and undo, and produces the final Cut
export. A linked clip plays from a rendered asset. If the Motion package is
missing, you can still use the last render while its media is available.
Use an editable import plan when you need to change supported objects in Cut.

## Check local availability

Call `system.motion_status {}` for a read-only check. Cut runs up to three
fixed Motion CLI commands with a time limit on each. It checks `runtime-probe`,
`connector catalog` and `connector describe connector.template-to-cut@1` without
a caller ID, provider login, connector execution, download or project change.

| `runtime.status` | What it means |
| --- | --- |
| `not-discovered` | Cut found no local candidate. You can still use native Cut templates and existing renders. |
| `unverified` | Cut found a candidate but could not verify the probe, catalog and descriptor together. Check the CLI and its version before relying on it. |
| `discovered-unmanaged` | The three responses agree. Cut reports `connector.execution` as `unqualified`. Even `availableOnRuntime: true` does not establish that a render will succeed. |

Cut checks `shellx-motion/runtime-probe@1`, `shellx-motion/capability-catalog@2`
and `shellx-motion/capability-descriptor@2`. A catalog entry alone cannot
enable a new Cut verb. Use the named operations below.

Install, Repair, Update and Remove are unavailable. The distribution blocker
`MOTION-DIST-01` means Cut lacks a verified immutable distribution manifest
and a matching platform artifact. A source checkout, PATH executable or npm
package cannot establish a managed installation, version or rollback point.

The CLI override is `SHELLX_MOTION_CLI`. Cut also recognizes the older
`SHELLX_MOTION_BIN`. Without an override, Cut checks for a Motion checkout
at the absolute path in `SHELLX_MOTION_ROOT`, then for `shellx-motion` on PATH.

## Choose a workflow

- **Generate in Cut.** Use `generate.list {"kind":"motion"}` and
  `generate.describe` to get template IDs, parameters and bounds. Check
  `generate.preview` before `generate.insert`. Native templates create
  editable Cut objects. Motion templates use the local CLI and insert rendered
  media. `generate.from_prompt` and `generate.storyboard` plan work in Cut.
  For provider-generated images or video, use `assets.generate`.
- **Render a Motion package or script.** Pass a package path or alias and
  `params` to `motion.template_to_cut`. For `motion.script_to_cut`, supply
  `shellx-motion/scripted-video@1` as an inline `script` or a `script_path`.
  Both verbs **default to `policy: "insert"`**. Set `policy: "preview"` to
  inspect the result without editing the timeline. Insert requires an open
  project and a real MP4. Cut applies the import plan and binds the editable
  source when the connector supplies its package directory.
- **Import an existing plan.** Use `motion.map_import` first to inspect the
  planned operations, warnings and media evidence. Then use `motion.apply_import`
  with `dryRun: false` to commit the import.
- **Change a linked clip.** Check `project.state`, edit the source in Motion,
  then explicitly refresh the render in Cut.

Template aliases resolve under `SHELLX_MOTION_TEMPLATE_ROOT` first. In a
Motion checkout, Cut tries `templates/shellx-product-pack` before the other
templates and legacy fixtures. Motion validates TemplateIR and owns the
package manifest, MotionIR, AssetIR, renderer and render receipts.

To open Generate, call `ui.open {"panel":"generate"}`. The other panel names
are `generate-prompt`, `generate-storyboard` and `generate-media`. Inspect
`ui.state` for the active surface. See the [Debug API](DEBUG_API.md) for
examples and the [verb reference](../../schema/verbs.json) for arguments.

## Monitor a Motion render

The template, script and linked refresh calls block until they finish. To
follow progress, choose a `job_id` before starting the call. Use 1–128 ASCII
letters, digits or characters from `._:-`. Call `motion.job.get` with the same
ID on a second connection. Keep the same project open.
`motion.job.list` returns live and retained jobs for that project,
including counts by state. Cut derives a stable `cut:<workspace-hash>` caller
ID for the project. Neither a caller override nor an all-callers query is
available.

- `pending` means waiting for capacity. `running` means work has begun.
  Wait at least `pollAfterMs` between polls. Stop when that field is absent
  or the state is `succeeded`, `failed`, `cancelled` or `skipped`.
- Check the terminal `outcome` even when an artifact exists. The job reports
  `receiptAvailable` without exposing the receipt path. `job_unknown`,
  `job_expired` and `job_not_visible` describe lookup failures. Check the
  active project and list its jobs before starting another render.
- Cut reads Motion's result even after a nonzero CLI exit. Treat
  `cancelled: true` or `render_cancelled` as stopped. Never retry a stopped
  render automatically. For `job_queue_timeout`, wait for capacity and retry.

In a `motion.link.refresh` response, `motion_job_id` identifies the Motion
render. The returned `job_id` belongs to Cut's subsequent media processing.
Use `jobs.status` for that ID.

## Validate and apply a plan

Pass the `path` of a `shellx-motion/cut-import-plan@1` file to either import
verb. Mapping never changes the project. Applying defaults to `dryRun: true`.
To run a real apply in the background, set both `dryRun: false` and
`background: true`. Use Cut's `jobs.*` controls, including `jobs.cancel`, for
that job. Cut uses `queued`, `running`, `done` and `failed` for its own jobs.

Cut uses the exact plan SHA-256 to recognize retries. A successful apply forms
one undo/redo action. A failed validation leaves the project unchanged. For
rendered imports, undo and the pre-import checkpoint cover the plan's assets
and clips together.

### Rendered media and receipts

A dry plan can describe a `plannedPath`. Real `rendered_media` operations
require a `shellx-motion/artifact-handle-ref@1`. Cut resolves legacy references
relative to the plan directory and SDK references from the artifact root of
`<artifactRoot>/.shellx-motion/cut/`. It checks the descriptor, operation,
media hashes, size, file signature and receipts, then probes the media with
`ffprobe`. Direct media paths, traversal, symlink escapes, changed bytes and
unknown operation, source, media or reference fields fail validation.

Receipt status is separate from job state. Cut accepts
`passed` and `warning` as successful receipt attestations and rejects other
values. Show the returned warnings, including reasons in
`unsupported`. Cut removes duplicate messages from the plan and receipt.

Read `lineageProofs` before interpreting the result.

- `verified` binds `shellx-motion/package-render-lineage@1` to the artifact
  handle, descriptor, operation, exact render inputs, render receipt and
  Cut-plan receipt. It covers the two base package hashes plus three
  `adapter.gltf` provenance hashes when present.
- `legacy-unverified` requires render and connector receipts. A legacy handle
  supplies no verified package lineage.
- With `packageDir`, Cut can compare the current package bytes to the recorded
  lineage. Inspect `currentPackage.status` for `exact`, `changed` or
  `unavailable` and `changedFields` for differences. This comparison records
  a snapshot. It neither authorizes nor invalidates the attested artifact.

### Editable objects

An `editable_lowering` plan requires a valid receipt, an exact mapping for
every field and an empty `unsupported` array. For unsupported effects, masks,
captions or transitions, request a `rendered_media` plan to preserve the
appearance.

- Text becomes a Cut title. Document backgrounds become full-canvas shapes.
  Rectangles, rounded rectangles, ellipses, circles and lines become native
  shapes. Use `title.update` and `shape.update` to edit them.
- Uniform opacity and `transform.x` / `transform.y` tracks map to clip-local
  `edit.keyframe` points for `opacity`, `pos_x` and `pos_y`. Positions are
  normalized to the document and can remain off-screen. Non-overlapping
  fades with one compatible easing can use opacity. Mixed easing, overlapping
  fades, fades combined with opacity keys and scale or rotation keys fail.
- A video layer or unprocessed normal-speed audio can refer to an existing
  Cut asset through `cut-asset:<id>`. This route excludes file paths and
  portable package media.
- Reimporting a changed plan for the same package and motion updates bound
  objects and their keyframes in place. Keep source layer IDs, native object
  kinds and timing unchanged. Cut refuses incompatible updates.

## Edit, relink or refresh a rendered clip

Find `motion_link` in `project.state.tracks[].clips[]`. This
`shellx-cut/motion-link@1` record identifies the
package, source revision, render, last receipt and fallback. Its path-free
`originAttestation` preserves the original import proof through replay,
reopen, undo/redo, refresh and relink. Cut checks local `availability` for
the source, plan, render and fallback when you request state.

- **Missing source.** For `missing-source`, check render and fallback
  availability separately. Use `motion.link.relink` with `clip` and
  `package_dir` to restore the binding. The package and motion IDs must
  match. Relinking leaves the pixels unchanged. The relink response reports
  `source-dirty`. Refresh explicitly when you want to update the picture.
- **Edit in Motion.** `motion.link.edit` validates the linked package and
  launches ShellX Motion with `--motion-package` and a private
  `--motion-cut-return-request`. Opening the editor leaves the Cut timeline
  unchanged. `SHELLX_CANVAS_BIN` and
  historical `shellx-canvas` executable names are backward-compatibility
  discovery fallbacks only.
- **Update the picture.** A changed plan or tracked package revision can
  produce `source-dirty`. Call `motion.link.refresh` to use the latest verified
  revision returned by the editor or the bound local package. Cut verifies
  the package identity, source revision, receipt and render digest before
  replacing the media in place. The clip ID, timeline slot, trim, look,
  effects and previous fallback survive. A failed refresh leaves the last
  good clip intact. A successful refresh can be undone in one step.

The Timeline marks linked clips with an `M`. The Inspector shows source and
render details plus a summary of keying, roto and tracking. Edit effects such
as particles, water, shaders and blur in Motion.

For tracking, start with `motion.link.tracking.inventory`. Use
`motion.link.tracking.request` with a normalized seed region for local point
or planar analysis. Check source freshness with `motion.link.tracking.inspect`,
apply transform keyframes with `motion.link.tracking.apply` and verify the
attachment with `motion.link.tracking.verify`. Use `motion.link.tracking.detach`
to restore the previous keyframes. Cut checks package identity, receipts
and the current link before attaching a new revision. Use
`motion.link.refresh` to replace the rendered picture in Cut.
