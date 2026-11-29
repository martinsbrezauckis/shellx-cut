// Helpers for browser tests that drive Cut's own list control (Select). Not a test file (the runner discovers
// only *.test.mjs): import it from a test.
//
//   await chooseOption(page, '[data-cut-color-working]', 'rec709')   (also: selectValue, selectOptions)
//
// It lives with the published tests because some of them use it.
//
// A native select was driven with page.selectOption(selector, value). The list is not native: it opens in the layer root
// (outside the app root), so the option is looked up on the page by its value.

// Escape a value for a double-quoted CSS string.
export const cssString = (value) => String(value).replace(/\\/g, '\\\\').replace(/"/g, '\\"').replace(/\r\n|[\n\r\f]/g, '\\a ')

/** The value the Select shows (what `select.value` was). */
export const selectValue = (page, trigger) => page.locator(trigger).getAttribute('data-cut-select-value')

/** Open the list of `trigger`, click the option with `value`, and wait until the list is gone. */
export async function chooseOption(page, trigger, value) {
  const button = page.locator(trigger)
  if ((await button.getAttribute('aria-expanded')) !== 'true') await button.click()
  await page.locator(`[data-cut-select-list] [data-cut-select-option="${cssString(value)}"]`).click()
  await page.locator('[data-cut-select-list]').waitFor({ state: 'detached' })
}

/** The options of `trigger`'s list as { value, label, greyed } (opens it, reads it, closes it with Escape). */
export async function selectOptions(page, trigger) {
  const button = page.locator(trigger)
  await button.click()
  const options = await page.locator('[data-cut-select-list] [role="option"]').evaluateAll((rows) => rows.map((row) => ({
    value: row.getAttribute('data-cut-select-option'),
    label: row.querySelector('.ds-select__option-label')?.textContent ?? row.textContent,
    greyed: row.getAttribute('aria-disabled') === 'true',
  })))
  await page.keyboard.press('Escape')
  return options
}
