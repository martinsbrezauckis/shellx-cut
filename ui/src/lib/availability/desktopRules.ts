import type { AvailabilityRule } from './types'

// Desktop file choosers share these rules across screens.
export const desktopRules: readonly AvailabilityRule[] = [{
  id: 'shell.desktop', family: 'shell', sentence: 'This action needs the desktop app.',
  absent: facts => facts.desktop === false,
}]
