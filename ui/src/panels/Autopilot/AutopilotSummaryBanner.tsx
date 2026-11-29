import { Notice } from '../../ds/feedback'
import type { AutopilotReport } from '../../lib/client'

export function AutopilotSummaryBanner({
  report,
}: {
  report: Pick<AutopilotReport, 'checks_pass' | 'policy' | 'plan' | 'summary_line'>
}) {
  const tone = report.checks_pass
    ? 'success'
    : report.policy === 'preview' && report.plan.some((p) => p.auto_fixable)
      ? 'info'
      : 'warning'
  return (
    <Notice
      tone={tone}
      data-cut-autopilot-summary
      data-cut-autopilot-pass={String(report.checks_pass)}
      live="off"
    >
      {report.summary_line}
    </Notice>
  )
}
