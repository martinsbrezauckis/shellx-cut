/** Agent/API region notes generated from the public Start schema. */
export function withRegionContract(text, verbs) {
  const start = verbs.find(verb => verb.name === 'screen_record.start')
  const region = start?.args?.properties?.region
  if (!region) return text
  text = text.replace('| Start, length & pause |', '| Start, area, length & pause |')
  text = text.replace(/^(\| `screen_record\.start` \| )(`[^`]*`)/m, (row, prefix, args) =>
    args.includes('region?') ? row : prefix + args.replace('monitor_id?,', 'monitor_id?, region?,'))
  const rect = region.oneOf[0].properties.rect.properties
  const begin = '<!-- generated:region-contract:start -->'
  const end = '<!-- generated:region-contract:end -->'
  const section = [begin, '### Record an exact part of a display', '',
    'Read `screen_record.doctor` and use `region_selection.supported` and its reason on this system. Full Doctor returns current `region_selection.displays` rows; status mode leaves native geometry unchecked.', '',
    `The coordinates are physical pixels local to one display's top-left. Left, top, width and height must be integers divisible by ${rect.left.multipleOf}; the minimum is ${rect.width.minimum} by ${rect.height.minimum}. The area must fit wholly inside that current display. Cut refuses invalid or changed geometry with a sentence, cause and next action; it never rounds, clamps or records the whole display instead.`, '',
    'Send an exact area from the current display or use a recent desktop selection. Use one method.', '',
    'A connected MCP/Debug agent may send exact geometry directly:', '',
    '```json', JSON.stringify({region:{monitor_id:'<monitor_id from current Doctor region display row>',geometry_id:'<geometry_id from that same row>',rect:{left:160,top:120,width:1280,height:720}},fps:30}, null, 2), '```', '',
    'Alternatively, send `region: {selection_id: "<one-use desktop selection>"}`. Either option excludes top-level `window`, `monitor` and `monitor_id`. Keep all ordinary Start options and use `expected_project_identity` from `project.state` when targeting an open project.', '',
    'A selection expires after 90 seconds and belongs to its server and project context, including no open project. Start consumes it once. If the area no longer matches, or after refusal, expiry, project change or server restart, choose it again. Keep selection handles out of logs, receipts, restored UI state and project files. A person chooses and reviews the area before normal Start and countdown. Cut records only the area you confirmed.', '',
    'Windows uses native display-region crop and macOS uses ScreenCaptureKit crop. On Linux, call `screen_record.preview_start` with `source:{kind:"portal"}` and `region_selection:true`, grant one display, and review its real frame inside Cut. Use the same public monitor and geometry IDs returned by `screen_record.preview_frame.region_selection` or the current Doctor row; rectangle coordinates use its physical stream dimensions, not the scaled preview or logical desktop. Normal Start consumes that same live portal stream within 90 seconds. Missing consent, a changed source or geometry, or expiry requires a new selection; Cut never falls back to recording the whole display. Linux crops before encoding.', end].join('\n')
  const a = text.indexOf(begin), b = text.indexOf(end)
  return a >= 0 && b > a ? text.slice(0,a) + section + text.slice(b+end.length) : text.trimEnd()+'\n\n'+section+'\n'
}
