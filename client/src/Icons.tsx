const paths = {
  settings: 'M3 7h3m4 0h11M3 17h11m4 0h3M6 7a2 2 0 1 1 4 0 2 2 0 0 1-4 0ZM14 17a2 2 0 1 1 4 0 2 2 0 0 1-4 0Z',
  info: 'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM12 11v5m0-9v.2',
  send: 'M3 7h17l-5-5M21 17H4l5 5',
  devices: 'M11 16H3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h15a1 1 0 0 1 1 1v2M8 16v4m-3 0h6M15 10h6a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-6a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1ZM17 18h2',
  history: 'M3 10a9 9 0 1 1 1.5 7M3 4v6h6m3-3v6l4 2',
  rename: 'm15 5 4 4M4 20l5-1L21 7l-4-4L5 15z',
  add: 'M12 5v14M5 12h14',
  check: 'm5 12 4 4 10-10',
  fold: 'M6 9l6 6 6-6',
  remove: 'M6 6l12 12M6 18 18 6',
  fly: 'M21 3 3 10l7 4 4 7zM10 14 21 3',
  next: 'm9 5 7 7-7 7',
  previous: 'm15 5-7 7 7 7',
  pause: 'M8 5v14m8-14v14',
  resume: 'M6 4l13 8-13 8Z',
  files: 'M9 3h11v14H9zM5 7v14h11',
  clipboard: 'M9 5H6a1 1 0 0 0-1 1v14a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V6a1 1 0 0 0-1-1h-3M9 3h6v4H9zM9 12h6m-6 4h4',
  open: 'M14 4h6v6M20 4l-9 9M10 5H5a1 1 0 0 0-1 1v13a1 1 0 0 0 1 1h13a1 1 0 0 0 1-1v-5',
  session: 'M13 3a9 9 0 1 1-9.8 10M12 7v5l3 2M4 3v6M1 6h6',
  image: 'M3 5h18v14H3zM3 15l6-6 6 6 2-2 4 4M16 9h.3',
  file: 'M5 2h9l5 5v15H5zM14 2v5h5M9 12h6m-6 4h4',
  device: 'M5 16V5a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v11M2 16h20l-1 3H3z',
  refresh: 'M20 9a8.5 8.5 0 1 0 0 6m0-11v5h-5',
  delete: 'M3.5 6.5h17M9 6V3.5h6V6M6 7l1 13.5h10L18 7M10 10v7m4-7v7',
  folder: 'M2.5 6a1 1 0 0 1 1-1H9l2 2h9.5a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-17a1 1 0 0 1-1-1ZM3 10h18',
  share: 'M12 15V3m-4 4 4-4 4 4M7 10H4v11h16V10h-3',
  in: 'M18 6 6 18M6 7v11h11',
  out: 'M6 18 18 6M7 6h11v11',
  done: 'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0Zm-14 0 3 3 6-6',
  warning: 'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM12 7v6m0 3v.15',
}

export function Icon({ name }: { name: keyof typeof paths }) {
  return <svg aria-hidden="true" viewBox="0 0 24 24"><path d={paths[name]} /></svg>
}

export function FileMark() {
  return (
    <svg className="file-mark" viewBox="0 0 94 105" aria-hidden="true">
      <rect x="17" y="13" width="57" height="77" rx="4" fill="var(--line)" transform="rotate(-9 47 56)" />
      <path fill="var(--panel)" d="M29 12h34l17 17v62q0 4-4 4H29q-4 0-4-4V16q0-4 4-4Z" />
      <path d="M62 12v14q0 4 4 4h14M36 40h31m-31 8h31m-31 8h20" />
      <path className="signature" d="M36 73q15-17 12-7t8 2q-2 8 10 1" stroke="var(--accent)" strokeWidth="2.2" />
    </svg>
  )
}
