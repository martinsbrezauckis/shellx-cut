// main.tsx — React entrypoint. Mounts App into #root.
//
// STYLESHEET ORDER (a rule that holds in the dev server and in the built bundle, tested by ds-css-order*.test.mjs): the shared layer
// loads FIRST. The three imports below come before any import that pulls a screen's stylesheet (App brings every panel's CSS), so at
// equal specificity a screen's own rule beats a shared `ds-*` rule, never the other way round. Shared components import no CSS of
// their own. The app shell keeps its place after the screens (it holds screen-level rules).
// theme.css stays the one file the test fixtures import (the same pieces); keep both lists in step (ds-css-order.test.mjs checks it).
import './styles/tokens.css'
import './styles/base.css'
import './ds/ds.css'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import App from './App'
import { initTheme } from './lib/themePref'
import ManualShell from './manual/ManualShell'
import { isManualShell } from './manual/protocol'
import { isMockRuntime, loadMockRuntime } from './mockBootstrap'
import './app/shell.css'

// Apply the persisted colour theme BEFORE first paint so a light-theme reload
// never flashes the dark default. Dark = no attribute (the :root baseline).
initTheme()

// Tag the WebView engine. WebView2 (Windows, Chromium) needs the transport-bar
// compositor-layer promotion (translateZ + contain:paint) so the playing <video> doesn't
// re-rasterize the SVG icons. On WebKit (macOS WKWebView / Linux WebKitGTK) that SAME
// promotion makes the icons shimmer at sub-pixel positions even with NO video — so CSS
// gates it behind :not(.engine-webkit). Chromium keeps the fix; WebKit opts out.
{
  const ua = navigator.userAgent
  // `navigator.vendor` is the robust signal — "Apple Computer, Inc." for WKWebView/Safari,
  // "Google Inc." for WebView2/Chromium — so it's not fooled by UA quirks. UA check kept as
  // a fallback (Linux WebKitGTK reports a Safari-less AppleWebKit UA + empty vendor).
  const isWebKit =
    navigator.vendor === 'Apple Computer, Inc.' ||
    (/AppleWebKit/.test(ua) && !/Chrome|Chromium|Edg\//.test(ua))
  if (isWebKit) {
    document.documentElement.classList.add('engine-webkit')
  }
}

function mount(): void {
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      {isManualShell() ? <ManualShell /> : <App />}
    </StrictMode>,
  )
}

// The built documentation/demo runtime needs its API/WebSocket adapter before
// React mounts. Production startup remains synchronous and does not load it.
if (isMockRuntime()) void loadMockRuntime().then(mount)
else mount()
