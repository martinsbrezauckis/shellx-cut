// The Autopilot inputs. Children of the "autopilot-work" group, so while a pass runs one line says why they wait.
import { RadioGroup } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { useControl } from '../../lib/availability'

type Policy = 'preview' | 'auto_low_risk'

export function AutopilotForm({ goal, policy, onGoal, onPolicy }: { goal: string; policy: Policy; onGoal: (value: string) => void; onPolicy: (value: Policy) => void }) {
  const goalAnswer = useControl('autopilot-goal', {})
  const modeAnswer = useControl('autopilot-mode', {})
  return (
    <>
      <TextField prose
        label="Goal (optional)"
        data-cut-autopilot-goal
        placeholder="e.g. clean up the cut for publish"
        value={goal}
        onChange={(event) => onGoal(event.target.value)}
        availability={goalAnswer}
      />
      <div className="dr-field" data-cut-autopilot-policy>
        <RadioGroup
          label="Mode"
          value={policy}
          onChange={(value) => onPolicy(value as Policy)}
          options={[
            { value: 'preview', label: 'Preview', hint: 'plan only, approve first', availability: modeAnswer, props: { 'data-cut-policy': 'preview' } },
            { value: 'auto_low_risk', label: 'Auto-fix', hint: 'apply low-risk fixes', availability: modeAnswer, props: { 'data-cut-policy': 'auto_low_risk' } },
          ]}
        />
      </div>
    </>
  )
}
