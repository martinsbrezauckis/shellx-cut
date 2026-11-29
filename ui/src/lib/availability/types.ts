/** Missing facts are unknown, never a definite no. No readiness/setup facts here. */
export interface AvailabilityFacts {
  desktop?: boolean
  os?: string
  pause?: boolean
  camera?: boolean
  microphoneChoice?: boolean
  liveTimer?: boolean
  sourcePreview?: boolean
  managedMotion?: boolean
}
export type AvailabilityAnswer =
  | { state: 'ready' }
  | { state: 'not-now'; reason: string; rule?: string; next?: NextStep }
  | { state: 'busy'; reason: string; rule?: string; next?: NextStep }
  | { state: 'absent'; family: 'kind' | 'system' | 'shell'; reason: string }

/** Local, explicit subject; do not turn no selection or an unprobed stream into false. */
export interface AvailabilitySubject {
  selectedKinds?: readonly ('video' | 'audio' | 'caption' | 'still' | 'title' | 'shape')[]
  streams?: { audio?: boolean; video?: boolean }
  outputShape?: string
  article?: { featureId?: string; editorTarget?: boolean }
  operation?: { timelinePosition?: number | null }
  embeddedManual?: boolean
}
export interface AvailabilityRule {
  id: string
  family: 'kind' | 'system' | 'shell'
  sentence: string
  /** Return true ONLY for definite inapplicability. */
  absent: (facts: Readonly<AvailabilityFacts>, subject: Readonly<AvailabilitySubject>) => boolean
}

// ---- Greying (0.6.200, the greying contract (GREYING.md)) -------------------

/** The one step that resolves a not-now answer. `label` is the person's words
 * on the link or button (absent: the sentence alone says it, e.g. "Select a
 * clip on the timeline first."); `surface` (a ui.open id) and `verb` are the
 * routes an agent can take. A rule names the step; the place that knows the
 * thing (this clip, this track) supplies the person's handler. */
export interface NextStep {
  label?: string
  surface?: string
  verb?: string
}

/** A condition under which a control that applies cannot run NOW. The sentence
 * says what is missing or happening and is the same on every route. */
export interface GreyRule {
  id: string
  /** not-now: the person can change it. busy: work is running; it ends by itself or by Cancel. */
  state: 'not-now' | 'busy'
  sentence: string
  next?: NextStep
}

/** Rule id -> true when that condition DEFINITELY holds now. undefined, null and
 * false never block (an unknown fact keeps the control usable). The first true
 * entry in written order decides. */
export type GreyConditions = Readonly<Record<string, boolean | null | undefined>>

/** A greyed answer, always traceable to its rule. */
export type GreyAnswer = { state: 'not-now' | 'busy'; rule: string; reason: string; next?: NextStep }

/** What ui.state.controls lists for one rendered control or group that cannot
 * run now. `id` is the control's data-cut-action (or the group's
 * data-cut-availability-group); ready and hidden controls are never listed. */
export type ControlEntry = { id: string; scope: 'control' | 'group' } & GreyAnswer

/** What useControl returns and what every shared component takes as its
 * `availability` prop: ready, or greyed with its rule, and the group that
 * greyed it when a greyed AvailabilityGroup encloses the control. */
export type ControlAnswer = { state: 'ready' } | (GreyAnswer & { group?: string })
