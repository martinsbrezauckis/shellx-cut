// Reach a tab of a shared Tabs strip the way a person does (dsfix1; this is the published tests' own copy, they may not import the private library): a strip that cannot
// hold every tab draws only WHOLE tabs and lists the others in its "More tabs" menu; a tab
// that is away stays in the page as `visibility: hidden` (data-ds-away="true"). If the tab
// is drawn, click it; if it is away, open More tabs of ITS strip and choose it there.
// `scope` is a Playwright page or locator; `selector` names the tab button (the `data-cut-*`
// attribute of its `props`). A tab that is not in the page at all fails with Playwright's own wait and message.
export async function openStripTab(scope, selector, options = {}) {
  const tab = scope.locator(selector).first()
  // wait for the strip to exist (a rail that is still opening), then see whether the tab is drawn
  await tab.waitFor({ state: 'attached', timeout: options.timeout })
  if (await tab.isVisible()) {
    try { await tab.click({ ...options, timeout: 2000 }); return } catch { /* the strip was still fitting: the tab went away; choose it in More tabs */ }
  }
  const value = await tab.getAttribute('data-cut-part-key')
  const more = tab.locator('xpath=ancestor::*[@role="tablist"][1]/parent::*/*[@data-cut-part="more"]')
  await more.click(options)
  await tab.page().locator(`[data-cut-more-tab="${value}"]`).click(options)
}
