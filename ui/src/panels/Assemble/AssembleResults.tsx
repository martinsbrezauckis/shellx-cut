import { Icon } from '../../icons'
import { Button } from '../../ds/controls'
import type { BrollPlaced, RepurposeClip, ScriptSegment, ShortsItem } from './assemblePlanModel'

const fmtTc = (ms: number) => {
  const s = Math.max(0, Math.round(ms / 1000))
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}
const fmtScore = (value: number) => Math.abs(value) <= 1 ? `${Math.round(value * 100)}%` : `${Math.round(value)}`

export function AssembleResults({
  shorts, repurposeClips, segments, placed, aspect, onSeek,
}: {
  shorts: ShortsItem[] | null
  repurposeClips: RepurposeClip[] | null
  segments: ScriptSegment[] | null
  placed: BrollPlaced[] | null
  aspect: string
  onSeek?: (atMs: number) => void
}) {
  return <>
    {shorts && shorts.length > 0 && <div className="as-results" data-cut-assemble-results="shorts">
      {shorts.map((item) => <div className="as-result-row" key={item.rank} data-cut-assemble-result={item.rank}>
        <div className="as-result-head"><span className="as-result-rank">#{item.rank}</span><span className="as-result-tc">{fmtTc(item.range_ms[0])}–{fmtTc(item.range_ms[1])}</span><span className="as-result-score">{fmtScore(item.score)}</span>
          {onSeek && <Button size="sm" variant="quiet" data-cut-assemble-jump={item.rank} onClick={() => onSeek(item.range_ms[0])}>Jump</Button>}</div>
        <p className="as-result-text">{item.title}</p><p className="as-result-reason">{Math.round(item.duration_ms / 1000)}s · {item.reframe?.aspect ?? aspect}{item.has_captions ? ' · captions' : ''}{item.factors ? ` · ${Object.entries(item.factors).map(([key, value]) => `${key.split('_')[0]} ${Math.round(value * 100)}`).join(' / ')}` : ''}</p>
      </div>)}
    </div>}
    {repurposeClips && repurposeClips.length > 0 && <div className="as-results" data-cut-assemble-results="repurpose">
      {repurposeClips.map((clip) => <div className="as-result-row" key={clip.rank} data-cut-assemble-result={clip.rank}>
        <div className="as-result-head"><span className="as-result-rank">#{clip.rank}</span><span className="as-result-tc">{fmtTc(clip.range_ms[0])}–{fmtTc(clip.range_ms[1])}</span><span className="as-result-score">{fmtScore(clip.score)}</span>
          {onSeek && <Button size="sm" variant="quiet" data-cut-assemble-jump={clip.rank} onClick={() => onSeek(clip.range_ms[0])}>Jump</Button>}</div>
        <p className="as-result-text">{clip.text}</p>{clip.reason && <p className="as-result-reason">{clip.reason}</p>}
      </div>)}
    </div>}
    {segments && segments.length > 0 && <div className="as-results" data-cut-assemble-results="from_script">
      {segments.map((segment) => <div className={`as-result-row ${segment.matched ? '' : 'as-result-row--unmatched'}`} key={segment.line_idx} data-cut-assemble-result={segment.line_idx} data-cut-assemble-matched={String(segment.matched)}>
        <div className="as-result-head"><span className="as-result-rank">{segment.matched ? <Icon name="check" size={14} tone="success" /> : '—'}</span><span className="as-result-line">{segment.script_line}</span>{segment.matched && <span className="as-result-score">{fmtScore(segment.score)}</span>}
          {segment.matched && segment.range_ms && onSeek && <Button size="sm" variant="quiet" data-cut-assemble-jump={segment.line_idx} onClick={() => onSeek(segment.range_ms![0])}>Jump</Button>}</div>
        {segment.matched && segment.text && <p className="as-result-text">{segment.text}</p>}
      </div>)}
    </div>}
    {placed && placed.length > 0 && <div className="as-results" data-cut-assemble-results="broll">
      {placed.map((item, index) => <div className="as-result-row" key={index} data-cut-assemble-result={index}>
        <div className="as-result-head"><span className="as-result-tc">@ {fmtTc(item.at_ms)}</span><span className="as-result-line">{item.query}</span>
          {onSeek && <Button size="sm" variant="quiet" data-cut-assemble-jump={index} onClick={() => onSeek(item.at_ms)}>Jump</Button>}</div>
      </div>)}
    </div>}
  </>
}
