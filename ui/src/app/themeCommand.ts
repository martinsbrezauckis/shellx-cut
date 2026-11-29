import { setTheme, type ThemeName } from '../lib/themePref'

/** Apply the same preference as the appearance controls. */
export function handleThemeCommand(theme: ThemeName): { theme: ThemeName; changed: boolean } {
  const current = document.documentElement.dataset.theme === 'light' ? 'light' : 'dark'
  setTheme(theme)
  return { theme, changed: current !== theme }
}
