import { useEffect, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'

export function WindowControls() {
  const [appWindow] = useState(getCurrentWindow)
  const [maximized, setMaximized] = useState(false)
  const toggle = maximized ? '还原' : '最大化'

  useEffect(() => {
    // Also track changes made by double-clicking the caption or using Win+Arrow.
    function sync() {
      void appWindow.isMaximized().then(setMaximized).catch(console.error)
    }
    sync()
    window.addEventListener('resize', sync)
    return () => window.removeEventListener('resize', sync)
  }, [appWindow])

  return (
    <div className="window-controls" role="group" aria-label="窗口控制">
      <button type="button" aria-label="最小化" title="最小化"
        onClick={() => void appWindow.minimize().catch(console.error)}>
        <svg aria-hidden="true" viewBox="0 0 12 12"><path d="M1 6.5h10" /></svg>
      </button>
      <button type="button" aria-label={toggle} title={toggle}
        onClick={() => void appWindow.toggleMaximize().catch(console.error)}>
        <svg aria-hidden="true" viewBox="0 0 12 12">
          <path d={maximized ? 'M3.5 3.5v-2h7v7h-2M1.5 3.5h7v7h-7z' : 'M1.5 1.5h9v9h-9z'} />
        </svg>
      </button>
      <button type="button" className="window-close" aria-label="关闭窗口" title="关闭窗口"
        onClick={() => void appWindow.close().catch(console.error)}>
        <svg aria-hidden="true" viewBox="0 0 12 12"><path d="m1.5 1.5 9 9m0-9-9 9" /></svg>
      </button>
    </div>
  )
}
