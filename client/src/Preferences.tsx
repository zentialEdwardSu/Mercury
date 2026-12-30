import { useLanguage } from './i18n'
import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Icon } from './Icons'
import { Dropdown } from './Dropdown'
import { UpdatePanel } from './UpdatePanel'
import type { LanguagePreference } from './i18n'
import { Diagnostics } from './DiagnosticsPanel'
import type { Dispatch, Snapshot } from './model'

type Operation = 'status' | 'grant' | 'settings' | 'radios' | 'firewall' | 'pickInbox' | 'resetInbox' | 'enableOpen' | 'disableOpen'
type Info = { version: string; missing?: string[]; inbox?: string; customInbox?: boolean; openAfter?: boolean }

export function Preferences({ android, miShare = 'off', dispatch, close }: {
  android: boolean; miShare?: Snapshot['miShare']; dispatch: Dispatch; close: () => void
}) {
  const { t, message, language, preference, change } = useLanguage()
  const [info, setInfo] = useState<Info>()
  const [problem, setProblem] = useState('')
  const [showLog, setShowLog] = useState(false)
  const [savingLanguage, setSavingLanguage] = useState(false)
  const choosing = useRef(false)
  const revision = useRef(0)
  async function open(action: Operation) {
    // Closing the native picker can refocus the window before the new path is saved.
    if (choosing.current) return
    const ticket = ++revision.current
    choosing.current = action === 'pickInbox' || action === 'resetInbox'
    try {
      const next = await invoke<Info>('preferences', { action })
      if (ticket !== revision.current) return
      setInfo(next)
      setProblem('')
    } catch (error) {
      if (ticket === revision.current) {
        setProblem(choosing.current && typeof error === 'string' ? error : 'settings_failed')
      }
    } finally {
      if (ticket === revision.current) choosing.current = false
    }
  }

  useEffect(() => {
    function refresh() { if (!document.hidden) void open('status') }
    refresh()
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [])
  const missing = info?.missing ?? []
  return (
    <section className="preferences">
      <div className="list-title">
        <h1>{t('settings')}</h1>
        <button className="round" onClick={close} aria-label={t('close_settings')}><Icon name="remove" /></button>
      </div>
      <div className="pref-row"><span>{t('version')}</span><span className="measure">{info?.version ?? '—'}</span></div>
      <div className="pref-row">
        {t('language')}
        <Dropdown<LanguagePreference> className="language-choice" label={t('language')} value={preference}
          disabled={savingLanguage}
          options={[
            { value: 'system', label: t('system') },
            { value: 'en', label: 'English', lang: 'en' },
            { value: 'zh-CN', label: '简体中文', lang: 'zh-CN' },
          ]}
          onChoose={async next => {
            setSavingLanguage(true)
            setProblem('')
            try { await change(next) }
            catch { setProblem('language_failed') }
            finally { setSavingLanguage(false) }
          }} />
      </div>
      <UpdatePanel android={android} />
      {android ? <>
        <button className="pref-row" onClick={() => void open('settings')}>{t('permissions')}
          <span>{!info ? '—' : missing.length ? missing.map(message).join(language === 'en' ? ', ' : '、') : t('granted')}<Icon name="next" /></span>
        </button>
        {missing.length > 0 && <button className="grant" onClick={() => void open('grant')}>{t('grant')}</button>}
      </> : <>
        <button className="pref-row inbox" onClick={() => void open('pickInbox')} title={info?.inbox}>
          {t('inbox')}<span>{info?.inbox ?? (info ? t('choose_again') : '—')}<Icon name="next" /></span>
        </button>
        {info?.customInbox && <button className="subtle reset-inbox" onClick={() => void open('resetInbox')}>{t('reset')}</button>}
        <button className="pref-row option" role="switch" aria-checked={!!info?.openAfter}
          disabled={!info} onClick={() => void open(info?.openAfter ? 'disableOpen' : 'enableOpen')}>
          {t('open_after')}<span />
        </button>
        <button className="pref-row option" role="switch" aria-checked={miShare !== 'off'}
          aria-describedby="mi-info" onClick={() => void dispatch({ action: 'setMiShare', value: miShare === 'off' })}>
          {t('mi_share')}<span />
        </button>
        <p id="mi-info" className="subtle">{t('mi_hint')}</p>
        {miShare === 'starting' && <p role="status" className="subtle">{t('mi_starting')}</p>}
        {miShare === 'error' && <p role="alert" className="alert">{t('mi_error')}</p>}
        <button className="pref-row" onClick={() => void open('radios')}>{t('wireless_permissions')}<Icon name="next" /></button>
        <button className="pref-row" onClick={() => void open('firewall')}>{t('firewall')}<Icon name="next" /></button>
      </>}
      <Diagnostics expanded={showLog} toggle={() => setShowLog(!showLog)} />
      {problem && <div role="alert" className="alert">{message(problem)}</div>}
    </section>
  )
}
