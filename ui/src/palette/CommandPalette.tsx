// CommandPalette.tsx — Cmd-K / Ctrl-K command palette.
//
// The agent-native discoverability surface: every editing tool one keystroke away,
// the win the native incumbents lack. Behaviour matches the contract:
//   • INSTANT summon (no enter animation — Raycast's deliberate choice for a
//     surface used dozens of times a day; the panel just appears).
//   • fuzzy rank over label + keywords + group.
//   • keyboard-first: ↑/↓ move, ↵ run, esc close; hover also sets the active row.
//   • right-aligned hints + group tags teach the keyboard in context (Linear).
// Self-contained: owns its open state + the global ⌘K listener; actions fire
// through Cut's existing `cut:*` event bus (see commands.ts), so it drives the real
// tools. Mounted once near the other overlays in App.
import { useEffect, useMemo, useState } from "react";
import { Icon } from "../icons";
import { isEditableTarget } from "../lib/dom";
import { CommandPalette as PaletteFrame, type PaletteRow } from "../ds/overlays";
import { Kbd } from "../ds/controls";
import { detectMenuKeyPlatform, menuKey, type MenuKeyPlatform } from "../panels/Timeline/menuKeys";
import { useControl } from "../lib/availability";
import type { RecordingWorkspaceAdmissionPhase } from "../panels/Record/recordingWorkspaceAdmission";
import { COMMANDS, commandLeavesRecord, type Command } from "./commands";

/**
 * Fuzzy score. -1 = no match (excluded); higher = better. Substring matches
 * (label > group > keyword) rank above subsequence matches, and a SPARSE
 * subsequence (the matched chars span far more than the query length) is rejected
 * — so e.g. "audio" doesn't drag in "Caption styles" via a scattered c-A-…-d-…-o.
 */
function score(cmd: Command, q: string): number {
  const needle = q.toLowerCase().trim();
  if (!needle) return 1;
  const label = cmd.label.toLowerCase();
  const kw = (cmd.keywords ?? "").toLowerCase();
  const grp = cmd.group.toLowerCase();
  // 1) strong substring matches, ranked by where the hit lands
  if (label.startsWith(needle)) return 1000 - label.length; // prefix wins, shorter first
  if (label.includes(needle)) return 850;
  if (grp === needle) return 700;          // exact group, e.g. "audio"
  if (kw.includes(needle)) return 600;     // a keyword contains the query
  if (grp.includes(needle)) return 500;
  // 2) subsequence fallback (typo tolerance) over label + keywords only
  const hay = `${label} ${kw}`;
  let at = 0, sc = 0, streak = 0, first = -1, last = -1;
  for (const ch of needle) {
    const idx = hay.indexOf(ch, at);
    if (idx === -1) return -1;
    if (first < 0) first = idx;
    last = idx;
    if (idx === at) { sc += 5 + streak; streak += 1; } else { sc += 1; streak = 0; }
    at = idx + 1;
  }
  // reject very sparse subsequences (avoids unrelated rows surfacing on short queries)
  if (needle.length >= 3 && last - first > needle.length * 4) return -1;
  return sc;
}

function rank(q: string): Command[] {
  if (!q.trim()) return COMMANDS;
  return COMMANDS.map((c) => ({ c, s: score(c, q) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s)
    .map((x) => x.c);
}

export function CommandPalette({ recordExitPhase = "idle" }: {
  /** The Record exit phase: while a capture must not be left, commands that would leave Record are greyed with its sentence. */
  recordExitPhase?: RecordingWorkspaceAdmissionPhase;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const close = () => setOpen(false);

  // Global ⌘K / Ctrl-K toggles the palette from anywhere (its own listener — the
  // app's main keydown handler bails on meta/ctrl, so this doesn't collide).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isEditableTarget(e.target)) return;
      if ((e.metaKey || e.ctrlKey) && (e.key === "k" || e.key === "K")) {
        e.preventDefault();
        setOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Start clean every time it opens.
  useEffect(() => {
    if (open) {
      setQuery("");
      setActive(0);
    }
  }, [open]);

  const results = useMemo(() => rank(query), [query]);
  // While a capture must not be left, the commands that would leave Record are greyed with the Record exit sentence
  // of the phase (the common rules, one per phase). The agent reads it as the control `command` in ui.state.
  const exitAnswer = useControl('command', {
    'record.exit-countdown': open && recordExitPhase === 'countdown',
    'record.exit-starting': open && recordExitPhase === 'starting',
    'record.exit-recording': open && recordExitPhase === 'recording',
    'record.exit-finalizing': open && recordExitPhase === 'finalizing',
    'record.exit-recovery': open && recordExitPhase === 'recovery',
  });

  // Keep the active index in range as results shrink.
  useEffect(() => {
    setActive((a) => Math.min(a, Math.max(0, results.length - 1)));
  }, [results.length]);

  if (!open) return null;

  const run = (row: PaletteRow) => {
    const command = results.find((c) => c.id === row.id);
    if (command) { close(); command.run(); }
  };

  return (
    <PaletteFrame
      data-cut-command-palette=""
      query={query}
      onQueryChange={(next) => { setQuery(next); setActive(0); }}
      rows={results.map((c) => ({
        id: c.id,
        label: c.label,
        description: c.description,
        icon: <Icon name={c.icon} size={16} />,
        hint: c.hint,
        group: c.group,
        title: c.description ?? c.label,
        availability: exitAnswer.state !== "ready" && commandLeavesRecord(c) ? exitAnswer : undefined,
        "data-cut-action": "command",
        "data-cut-command": c.id,
        "data-cut-command-manual": c.manualId ?? undefined,
      }))}
      onRun={run}
      activeIndex={active}
      onActiveIndexChange={setActive}
      onClose={close}
      placeholder="Search commands…"
      closeKey="esc"
      inputProps={{ "data-cut-command-search": "", spellCheck: false }}
      empty={`No commands match “${query}”.`}
      footer={<CommandPaletteFooter />}
    />
  );
}

export function CommandPaletteFooter({ platform = detectMenuKeyPlatform() }: { platform?: MenuKeyPlatform }) {
  return (
    <>
      <span><kbd className="ds-kbd">↑</kbd> <kbd className="ds-kbd">↓</kbd> navigate</span>
      <span><kbd className="ds-kbd">↵</kbd> run</span>
      <span>ShellX Cut · <Kbd keys={menuKey("Mod+K", platform)} /></span>
    </>
  );
}
