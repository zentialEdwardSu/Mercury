import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { translator } from './messages'
import type { Language } from './messages'

export type LanguagePreference = 'system' | Language
type Selection = { preference: LanguagePreference; language: Language }
type Locale = Selection & ReturnType<typeof translator> & {
  change: (preference: LanguagePreference) => Promise<void>
}

const Context = createContext<Locale | undefined>(undefined)

export function useLanguage(): Locale {
  const locale = useContext(Context)
  if (!locale) throw new Error('Missing language provider')
  return locale
}

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [selection, setSelection] = useState<Selection>(() => ({
    preference: 'system',
    language: /^zh(?:-|$)/i.test(navigator.language) ? 'zh-CN' : 'en',
  }))
  const revision = useRef(0)
  const saving = useRef(false)
  const change = useCallback(async (preference?: LanguagePreference) => {
    if (saving.current || !isTauri()) return
    const ticket = ++revision.current
    saving.current = !!preference
    try {
      const result = await invoke<Selection>('language', { preference: preference ?? null })
      if (ticket === revision.current) setSelection(current =>
        current.preference === result.preference && current.language === result.language ? current : result)
    } finally {
      if (ticket === revision.current) saving.current = false
    }
  }, [])
  useEffect(() => {
    const sync = () => { void change().catch(() => {}) }
    sync()
    window.addEventListener('languagechange', sync)
    window.addEventListener('focus', sync)
    return () => {
      window.removeEventListener('focus', sync)
      window.removeEventListener('languagechange', sync)
    }
  }, [change])
  useEffect(() => { document.documentElement.lang = selection.language }, [selection.language])
  const locale = useMemo(() => ({ ...selection, ...translator(selection.language), change }), [selection, change])
  return <Context.Provider value={locale}>{children}</Context.Provider>
}
