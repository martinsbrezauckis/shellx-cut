// components/ThemeToggle.tsx — light/dark colour-theme switch.
//
// Two presentations of the SAME control (both drive lib/themePref):
//   • variant="icon"  — a compact topbar icon button (sun when light is active,
//     moon when dark), for at-a-glance switching.
//   • variant="row"   — a labelled segmented control for the Setup/Environment hub.
//
// The theme is a global side effect (an attribute on <html>), so the only React
// state here is the icon/label reflection; setTheme() does the persistence + apply.
// Relay-drivable: data-cut-theme-toggle + data-cut-theme expose state to the API.
//
// Callers: topbar/index.tsx (icon), panels/Environment/index.tsx (row).
import { useEffect, useState } from 'react'
import { Icon } from '../icons'
import { IconButton, Segmented } from '../ds/controls'
import { getTheme, setTheme, THEME_CHANGE_EVENT, type ThemeName } from '../lib/themePref'

export default function ThemeToggle({ variant = 'icon' }: { variant?: 'icon' | 'row' }) {
  const [theme, setLocal] = useState<ThemeName>(getTheme)

  useEffect(() => {
    const sync = (event: Event) => {
      const next = (event as CustomEvent<ThemeName>).detail
      setLocal(next === 'light' || next === 'dark' ? next : getTheme())
    }
    document.addEventListener(THEME_CHANGE_EVENT, sync)
    return () => document.removeEventListener(THEME_CHANGE_EVENT, sync)
  }, [])

  const apply = (next: ThemeName) => {
    setTheme(next)
  }
  const toggle = () => apply(theme === 'light' ? 'dark' : 'light')

  if (variant === 'row') {
    // Labelled choice for the settings drawer.
    return (
      <div className="theme-toggle-row" data-cut-theme={theme}>
        <span className="theme-toggle-label">Appearance</span>
        <Segmented
          label="Interface theme"
          mode="toggle"
          size="sm"
          value={theme}
          onChange={(next) => apply(next === 'light' ? 'light' : 'dark')}
          options={[
            { value: 'dark', label: 'Dark', icon: <Icon name="themeDark" size={14} />, props: { 'data-cut-theme-set': 'dark' } },
            { value: 'light', label: 'Light', icon: <Icon name="themeLight" size={14} />, props: { 'data-cut-theme-set': 'light' } },
          ]}
        />
      </div>
    )
  }

  // Compact icon button (topbar). Shows the theme you'd switch TO is implied by the
  // CURRENT-state glyph: sun = light active, moon = dark active.
  return (
    <IconButton
      variant="quiet"
      data-cut-theme-toggle
      data-cut-theme={theme}
      label={theme === 'light' ? 'Switch to dark theme' : 'Switch to light theme'}
      tooltip={theme === 'light' ? 'Light theme — click for dark' : 'Dark theme — click for light'}
      icon={<Icon name={theme === 'light' ? 'themeLight' : 'themeDark'} size={16} />}
      onClick={(e) => {
        e.currentTarget.blur()
        toggle()
      }}
    />
  )
}
