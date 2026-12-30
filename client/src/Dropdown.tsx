import { useId, useLayoutEffect, useRef, useState } from 'react'
import type { ReactNode } from 'react'
import { Icon } from './Icons'

type Choice<T extends string> = {
  value: T
  label: string
  lang?: string
  shortcut?: string
  icon?: ReactNode
}

export function Dropdown<T extends string>({ children, className, label, options, value, disabled, onChoose }: {
  children?: ReactNode
  className: string
  label: string
  options: Choice<T>[]
  value?: T
  disabled: boolean
  onChoose: (value: T) => void
}) {
  const id = useId()
  const trigger = useRef<HTMLButtonElement>(null)
  const menu = useRef<HTMLDivElement>(null)
  const selected = options.find(option => option.value === value)
  const [open, setOpen] = useState(false)

  // CSS can flip the popover as the window or scroll position changes.
  // Keep the square edges on the join, whichever way the menu opens.
  useLayoutEffect(() => {
    const panel = menu.current
    const control = trigger.current
    if (!open || !panel || !control) return
    const align = () => {
      const { top, height } = control.getBoundingClientRect()
      panel.toggleAttribute('data-above', panel.getBoundingClientRect().top < top)
      panel.style.setProperty('--trigger-height', height + 'px')
    }
    align()
    window.addEventListener('resize', align)
    document.addEventListener('scroll', align, true)
    return () => {
      window.removeEventListener('resize', align)
      document.removeEventListener('scroll', align, true)
    }
  }, [open])
  return (
    <div className={'dropdown ' + className}>
      {children}
      <button ref={trigger} className="dropdown-toggle" title={label} disabled={disabled || !options.length}
        aria-label={selected ? label + ' · ' + selected.label : label}
        popoverTarget={id} aria-controls={id} aria-haspopup="menu"
        onKeyDown={event => {
          if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return
          event.preventDefault()
          menu.current?.showPopover()
        }}>
        {selected && <span lang={selected.lang}>{selected.label}</span>}
        <Icon name="fold" />
      </button>
      <div ref={menu} id={id} className="dropdown-menu" role="menu" popover="auto" aria-label={label}
        onToggle={event => {
          setOpen(event.newState === 'open')
          if (event.newState !== 'open') return
          const panel = event.currentTarget
          const item = panel.querySelector<HTMLButtonElement>('[aria-checked="true"]') ?? panel.querySelector('button')
          item?.focus({ preventScroll: true })
        }}
        onBlur={event => {
          if (event.relatedTarget && event.relatedTarget !== trigger.current &&
            !event.currentTarget.contains(event.relatedTarget)) event.currentTarget.hidePopover()
        }}
        onKeyDown={event => {
          if (!options.length) return
          const last = options.length - 1
          const index = Array.from(event.currentTarget.children).indexOf(event.target as Element)
          let next
          switch (event.key) {
            case 'ArrowDown': next = index < 0 || index === last ? 0 : index + 1; break
            case 'ArrowUp': next = index <= 0 ? last : index - 1; break
            case 'Home': next = 0; break
            case 'End': next = last; break
            default: return
          }
          event.preventDefault()
          const item = event.currentTarget.children[next] as HTMLButtonElement
          item.focus({ preventScroll: true })
          item.scrollIntoView({ block: 'nearest' })
        }}>
        {options.map(option => (
          <button key={option.value} role={selected ? 'menuitemradio' : 'menuitem'} tabIndex={-1}
            aria-checked={selected ? selected === option : undefined} aria-keyshortcuts={option.shortcut}
            lang={option.lang} disabled={disabled} onClick={() => {
              menu.current?.hidePopover()
              trigger.current?.focus({ preventScroll: true })
              if (selected !== option) onChoose(option.value)
            }}>
            {option.icon}{option.label}
            {selected === option && <Icon name="check" />}
          </button>
        ))}
      </div>
    </div>
  )
}
