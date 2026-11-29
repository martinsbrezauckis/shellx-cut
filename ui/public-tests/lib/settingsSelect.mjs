// Cut's own list control (the shared Select) replaced the native <select> of Settings: its trigger is a
// combobox button and its options are drawn in the layer root, outside the Settings panel. A test chooses an
// option by pressing the trigger and then the option part (`data-cut-part="option"`, key = the value).
// A fake page used by the unit tests of the sweep still offers selectOption, so a trigger that has
// no `evaluate` (or is a real <select>) keeps the native route.
export async function chooseFromSelect(page, trigger, value) {
  const native = typeof trigger.evaluate === 'function'
    ? await trigger.evaluate((el) => el.tagName === 'SELECT').catch(() => false)
    : typeof trigger.selectOption === 'function'
  if (native) { await trigger.selectOption(value); return }
  await trigger.click()
  await page.locator(`[role="listbox"] [data-cut-part="option"][data-cut-part-key="${value}"]`).click()
}
