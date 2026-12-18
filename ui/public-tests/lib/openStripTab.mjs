import { cssString } from './dsSelect.mjs'

// A tab that does not fit remains attached but hidden. Use its own strip's
// More button, then find the menu item on the page, outside the strip.
// Both browser adapters support CSS selectors for these controls.
export async function openStripTab(scope, selector, options = {}) {
  const tab = scope.locator(selector).first()
  // wait for the strip to exist (a rail that is still opening), then see whether the tab is drawn
  await tab.waitFor({ state: 'attached', timeout: options.timeout })
  if (await tab.isVisible()) {
    try {
      await tab.click({ timeout: 10_000, ...options })
      return
    } catch (error) {
      // Only a refit that actually hid this tab warrants switching controls.
      // Keep the driver's click diagnostics for an intercepted or slow click.
      if (await tab.isVisible().catch(() => true)) throw error
    }
  }
  const value = await tab.getAttribute('data-cut-part-key')
  const moreId = await tab.evaluate((element) => element.closest('[role="tablist"]')?.parentElement?.querySelector('[data-cut-part="more"]')?.id || '')
  if (!value || !moreId) throw new Error('hidden tab has no matching More tabs control')
  const page = scope.keyboard ? scope : tab.page()
  await page.locator(`[id="${cssString(moreId)}"]`).click(options)
  await page.locator(`[data-cut-more-tab="${cssString(value)}"]`).click(options)
}
