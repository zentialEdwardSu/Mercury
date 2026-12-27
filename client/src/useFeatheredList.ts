import { useLayoutEffect, useRef } from 'react'

// Recheck when content changes even if the list is already at its height cap.
export function useFeatheredList(count: number, expanded?: string, compact?: boolean) {
  const ref = useRef<HTMLUListElement>(null)
  useLayoutEffect(() => {
    const list = ref.current
    if (!list) return
    const edges = () => {
      list.toggleAttribute('data-above', list.scrollTop > 1)
      list.toggleAttribute('data-below', list.scrollHeight - list.clientHeight - list.scrollTop > 1)
    }
    edges()
    const observer = new ResizeObserver(edges)
    observer.observe(list)
    list.addEventListener('scroll', edges, { passive: true })
    return () => {
      observer.disconnect()
      list.removeEventListener('scroll', edges)
    }
  }, [count, expanded, compact])
  return ref
}
