import { expect, test } from '@playwright/test'
import type { ActiveTransfer, Completion, RunningTransfer } from '../src/model'
import { files, launch } from './contract'

function job(id: string, phase: ActiveTransfer['phase'], incoming = false): RunningTransfer {
  return {
    id, stage: phase, canCancel: true, canRetry: phase === 'failed',
    canPause: phase === 'sending' || phase === 'receiving',
    active: {
      name: id, peer: incoming ? 'Pixel' : '书房电脑', phase, incoming,
      index: 3, count: 8, bytes: 650, size: 1000,
    },
  }
}
const tasks = [
  job('长文件名应在末尾显示省略号.mp4', 'sending'), job('路线地图.pdf', 'asking', true),
  job('周末出行费用明细与预算.xlsx', 'queued'), job('街景照片.zip', 'failed', true),
  job('沿海公路.jpg', 'receiving', true), job('采访录音.m4a', 'sending'),
]

test('Android panel fills phones and stays aligned right on landscape screens and tablets', async ({page}) => {
  await launch(page, {android: true, tasks})
  const panel = page.locator('.task-panel')
  for (const [width, height] of [[390, 844], [844, 390], [800, 1280], [1280, 800], [430, 932]]) {
    await page.setViewportSize({width, height})
    const box = (await panel.boundingBox())!
    expect(box.width).toBe(Math.min(440, width))
    expect(box.x + box.width).toBe(width)
    await expect(panel.locator('progress').first()).toBeInViewport({ratio: 1})
    await panel.locator('.task-fold').click()
    const mini = (await panel.boundingBox())!
    expect(mini.width).toBeLessThan(box.width)
    expect(mini.x + mini.width).toBe(width)
    await panel.locator('.task-fold').click()
  }
})

for (const android of [false, true]) {
  test((android ? 'Android' : 'Windows') + ' filename ellipsis, fixed controls and 4½ task rows', async ({page}, info) => {
    await page.setViewportSize(android ? {width: 390, height: 844} : {width: 950, height: 692})
    await launch(page, {android, tasks})
    const rows = page.locator('.task-rows')
    const first = page.locator('.task-line').first()
    const name = first.locator('.task-name')
    await expect(rows.locator('li')).toHaveCount(6)
    await expect(first).toHaveText(tasks[0].id)
    await expect(rows).toHaveCSS('scrollbar-width', 'none')
    await expect(name).toHaveCSS('overflow', 'hidden')
    await expect(name).toHaveCSS('white-space', 'nowrap')
    await expect(name).toHaveCSS('text-overflow', 'ellipsis')
    await expect(name).toHaveAttribute('title', tasks[0].id)
    if (android) {
      const panel = (await page.locator('.task-panel').boundingBox())!
      expect([panel.x, panel.width]).toEqual([0, 390])
      const handle = (await page.locator('.task-fold svg').boundingBox())!
      expect((await name.boundingBox())!.x - handle.x - handle.width).toBeLessThanOrEqual(8)
    }
    const width = (await name.boundingBox())!.width
    expect(await name.evaluate(e => e.scrollWidth > e.clientWidth)).toBe(true)
    expect(await rows.evaluate(e => e.clientHeight / e.querySelector('button')!.clientHeight)).toBe(4.5)
    expect(await rows.locator('li').evaluateAll(els => els.slice(0,4).map(el=>el.dataset.signal)))
      .toEqual(['active','confirm','waiting','error'])
    await expect(rows).toHaveAttribute('data-below', '')
    await expect(rows).not.toHaveAttribute('data-above', '')
    await expect(rows).toHaveCSS('mask-image', /linear-gradient/)
    await expect(page.getByRole('main')).toHaveCSS('mask-image', /linear-gradient/)
    await page.screenshot({path: info.outputPath('full.png')})
    await rows.evaluate(e => { e.scrollTop = e.scrollHeight })
    await expect(rows).toHaveAttribute('data-above', '')
    await expect(rows).not.toHaveAttribute('data-below', '')
    await rows.evaluate(e => { e.scrollTop = 0 })
    await expect(rows).not.toHaveAttribute('data-above', '')
    await first.click()
    await expect(rows.locator('.task-detail')).toContainText('3 / 8')
    if (android) {
      await page.setViewportSize({width:320, height:640})
      await expect(page.locator('.empty .file-mark')).toBeHidden()
      await expect(page.locator('.draft-sources')).toBeInViewport({ratio:1})
      await page.setViewportSize({width:390, height:844})
      await expect(page.locator('.empty .file-mark')).toBeVisible()
    }
    await page.getByRole('button',{name:'暂停'}).click()
    await expect(rows.locator('li').first()).toHaveAttribute('data-signal','waiting')
    await page.getByRole('button',{name:'继续'}).click()
    await expect(rows.locator('li').first()).toHaveAttribute('data-signal','active')
    await page.locator('.task-line').nth(3).click()
    await expect(rows.locator('.task-detail')).toBeInViewport({ratio:1})
    await page.screenshot({path: info.outputPath('detail.png')})
    await page.getByRole('button',{name:'重试'}).click()
    await expect(rows.locator('li').nth(3)).toHaveAttribute('data-signal','active')
    await page.getByRole('button',{name:'取消接收'}).click()
    await expect(rows.locator('li')).toHaveCount(5)
    await page.getByRole('button',{name:'最小化到右侧'}).click()
    await expect(rows.locator('progress, .task-light')).toHaveCount(0)
    await expect(first.locator('.task-percent')).toHaveText('65%')
    const [file, signal, percent] = await first.locator(':scope > *').evaluateAll(
      elements => elements.map(el => el.getBoundingClientRect().toJSON()))
    expect(signal.left - file.right).toBe(percent.left - signal.right)
    await expect(name).toHaveCSS('overflow', 'hidden')
    await expect(name).toHaveCSS('white-space', 'nowrap')
    await expect(name).toHaveCSS('text-overflow', 'ellipsis')
    await expect(name).toHaveAttribute('title', tasks[0].id)
    expect((await name.boundingBox())!.width).toBeLessThan(width)
    expect(await rows.evaluate(e => e.clientHeight / e.querySelector('button')!.clientHeight)).toBe(4.5)
    await page.emulateMedia({colorScheme:'dark'})
    await rows.evaluate(e => { e.scrollTop = 0 })
    await expect(rows).toHaveAttribute('data-below', '')
    await expect(rows).not.toHaveAttribute('data-above', '')
    await page.screenshot({path:info.outputPath('mini.png')})
    await first.press('Enter')
    await expect(rows.locator('.task-detail')).toBeVisible()
    await page.evaluate(() => {
      Object.assign(window.driver.running().active!, {name:'next.pdf', index:4, bytes:780})
      window.driver.notify()
    })
    await expect(first).toHaveText('next.pdf')
    await expect(first.locator('progress')).toHaveAttribute('value','78')
    await expect(rows.locator('.task-detail')).toContainText('4 / 8')
    await page.getByRole('button',{name:'选择文件',exact:true}).click()
    await page.getByRole('button',{name:'发送至 书房电脑'}).click()
    await expect(rows.locator('li')).toHaveCount(6)
    await page.getByRole('button',{name:'记录',exact:true}).click()
    await expect(rows).toBeVisible()
    await expect(page.getByRole('main',{name:'记录'})).toBeVisible()
  })
}

test('completion gallery appends by task and closes only after a successful receipt action', async ({page}, info) => {
  const completions: Completion[] = [
    {id:'a', name:'阅读笔记.pdf', peer:'Phone', incoming:true, files:[{...files[0], folder:true}], total:1},
    {id:'b', name:'/batch/2', peer:'书房电脑', incoming:true, files:[
      {...files[1], folder:true}, {...files[2], copyable:true, folder:true},
    ], total:2},
  ]
  await page.setViewportSize({width:390,height:844})
  await launch(page,{completions, tasks:[tasks[0]]})
  const strip = page.locator('.gallery-strip')
  const heading = page.locator('.gallery h1')
  await expect(heading).toHaveText('阅读笔记.pdf')
  await expect(page.getByRole('button',{name:'添加到剪贴板'})).toHaveCount(0)
  await strip.getByText('2 个文件').click()
  await page.locator('.gallery-files').getByRole('button',{name:'书单.txt'}).click()
  await expect(heading).toHaveText('书单.txt')
  await page.evaluate(() => {
    window.driver.snapshot.completions.push({id:'c', name:'sent.png', peer:'PC', incoming:false,
      total:1, files:[{id:'sent', name:'sent.png', size:100}]})
    window.driver.rejectAction = 'copyReceived'
    window.driver.notify()
  })
  await expect(strip.locator('button')).toHaveCount(3)
  await expect(heading).toHaveText('书单.txt')
  await page.screenshot({path:info.outputPath('gallery.png')})
  await page.getByRole('button',{name:'添加到剪贴板'}).click()
  await expect(page.getByRole('alert')).toContainText('操作失败')
  await expect(heading).toHaveText('书单.txt')
  await page.getByRole('button',{name:'添加到剪贴板'}).click()
  await expect(heading).toHaveText('sent.png')
  await expect(page.locator('.gallery-actions')).toHaveCount(0)
  await page.getByRole('button',{name:'完成', exact:true}).click()
  await expect(heading).toHaveText('阅读笔记.pdf')
  await expect(strip).toHaveCount(0)
  await page.getByRole('button',{name:'在文件夹中显示'}).click()
  await expect(page.locator('.gallery')).toHaveCount(0)
  const actions = await page.evaluate(() => window.driver.requests.filter(r=>r.action!=='foreground'))
  expect(actions).toEqual([
    {action:'copyReceived',id:'note-3'},{action:'copyReceived',id:'note-3'},
    {action:'dismissCompletion',id:'b'},{action:'dismissCompletion',id:'c'},
    {action:'openFolder',id:'note-1'},{action:'dismissCompletion',id:'a'},
  ])
})

test('retry keeps a partial receipt out of the gallery until the batch ends', async ({page}) => {
  await launch(page, {tasks: [tasks[3]], android: true})
  await expect(page.locator('.gallery')).toHaveCount(0)
  await expect(page.locator('.task-rows')).toHaveCSS('mask-image', 'none')
  await page.locator('.task-line').click()
  await page.getByRole('button',{name:'重试'}).click()
  await expect(page.locator('.gallery')).toHaveCount(0)
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.snapshot.completions = [{id:'stopped', name:'file.txt', peer:'Phone', total:3,
      incoming:true, files:[{id:'saved', name:'file.txt', size:1, copyable:true, folder:true}]}]
    window.driver.notify()
  })
  await expect(page.locator('.gallery-peer')).toContainText('1 / 3')
  await expect(page.getByRole('button',{name:'新建传输'})).toHaveCount(0)
  await page.keyboard.press('Control+o')
  await expect(page.locator('.draft')).toBeVisible()
  await page.getByRole('button',{name:'已完成的任务 (1)'}).click()
  await page.getByRole('button',{name:'打开',exact:true}).click()
  await expect(page.locator('.gallery')).toHaveCount(0)
  await expect(page.locator('.draft')).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests.filter(r=>r.action==='openReceived'))).toEqual([
    {action:'openReceived',id:'saved'},
  ])
})

test('invitation, manual acceptance for each batch and session termination', async ({page}) => {
  await launch(page)
  const devices = page.getByRole('button',{name:'设备', exact:true})
  await devices.click()
  await expect(page.getByRole('button',{name:/邀请临时会话.*Kindle/})).toHaveCount(0)
  await page.getByRole('button',{name:'邀请临时会话 客厅平板'}).click()
  await expect(page.getByText('等待对方接受临时会话邀请')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.snapshot.peers[2].temporary = true
    window.driver.snapshot.prompt = {kind:'receive', id:'offer', message:'file.txt', count:1, peer:'客厅平板'}
    window.driver.notify()
  })
  await expect(page.getByRole('dialog')).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests.some(r => r.action === 'respond'))).toBe(false)
  await page.getByRole('button',{name:'拒绝'}).click()
  await page.getByText('客厅平板',{exact:true}).click()
  await expect(page.getByRole('switch')).toHaveCount(0)
  await page.getByRole('button',{name:'结束会话'}).click()
  await expect(page.getByRole('button',{name:'邀请临时会话 客厅平板'})).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.prompt = {kind:'invite', id:'temp', peer:'PC'}
    window.driver.notify()
  })
  await expect(page.locator('dialog .invitation-peer')).toHaveText('PC')
  await expect(page.locator('dialog p')).toHaveCount(0)
  await expect(page.locator('dialog .pin')).toHaveCount(0)
  await page.getByRole('button',{name:'允许'}).click()
  expect(await page.evaluate(() => window.driver.requests.filter(r=>r.action==='respond'))).toEqual([
    {action:'respond',id:'offer',value:'no'}, {action:'respond',id:'temp',value:'yes'},
  ])
})

test('foreground paste previews text or images, and folder selection can join a draft', async ({page}) => {
  await launch(page, {android:false})
  await page.evaluate(() => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain','https://example.com/a?b=1')
    document.dispatchEvent(new ClipboardEvent('paste',{clipboardData}))
  })
  await expect(page.getByRole('textbox')).toHaveValue('https://example.com/a?b=1')
  expect(await page.evaluate(() => window.driver.requests.some(r => r.action === 'addContent'))).toBe(false)
  await page.getByRole('button',{name:'加入待发'}).click()
  await expect(page.getByText('paste.txt')).toBeVisible()
  await expect(page.getByText('https://example.com/a?b=1')).toHaveCount(0)
  await page.getByRole('button',{name:'文本或剪贴板'}).click()
  await page.getByRole('textbox').evaluate(async el => {
    const clipboardData = new DataTransfer()
    const file = await new Promise<File>(resolve => document.createElement('canvas').toBlob(
      blob=>resolve(new File([blob!], 'screenshot.png', {type:'image/png'}))))
    clipboardData.items.add(file)
    el.dispatchEvent(new ClipboardEvent('paste',{clipboardData,bubbles:true}))
  })
  await expect(page.getByRole('img',{name:'预览'})).toBeVisible()
  await page.getByRole('button',{name:'加入待发'}).click()
  await expect(page.getByText('2 个文件')).toBeVisible()
  await expect(page.locator('main img')).toHaveCount(0)
  await page.getByRole('button',{name:'更多文件选项'}).click()
  await page.getByRole('menuitem',{name:'发送文件夹'}).click()
  await expect(page.getByText('3 个文件')).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests.some(r=>r.action==='send'))).toBe(false)
})

test('history supports context menu, long press and keyboard copy, only for incoming supported files', async({page}) => {
  await launch(page, {history:files.map((file,i)=>({...file, incoming:i!==1, copyable:i!==0,
    time:Date.now(), peer:'computer', status:'received'}))})
  await page.getByRole('button',{name:'记录',exact:true}).click()
  const copy = page.getByRole('button',{name:'添加到剪贴板'})
  for(const file of files.slice(0,2)) {
    await page.getByText(file.name).click({button:'right'})
    await expect(copy).toHaveCount(0)
  }
  const entry=page.locator('.entry').last()
  await entry.click({button:'right'})
  await copy.locator('svg').click()
  await entry.press('Shift+F10')
  await expect(copy).toBeFocused()
  await copy.press('Escape')
  await expect(copy).toHaveCount(0)
  const touch = await page.context().newCDPSession(page)
  const box = (await entry.boundingBox())!
  await touch.send('Input.dispatchTouchEvent', {
    type:'touchStart', touchPoints:[{x:box.x + 32, y:box.y + box.height / 2}],
  })
  await expect(copy).toBeFocused()
  await touch.send('Input.dispatchTouchEvent', { type:'touchEnd', touchPoints:[] })
  // Reproduce the focus transfer from Android WebView's compatibility click.
  await entry.focus()
  await expect(copy).toBeVisible()
  await copy.press('Enter')
  await touch.detach()
  expect(await page.evaluate(() => window.driver.requests.filter(r=>r.action==='copyReceived'))).toEqual([
    {action:'copyReceived',id:'note-3'}, {action:'copyReceived',id:'note-3'},
  ])
})

test('short window reserves space for both pickers when tasks are expanded', async ({ page }) => {
  await page.setViewportSize({ width: 340, height: 380 })
  await launch(page, { android: false, tasks })
  await page.locator('.task-line').first().click()
  await expect(page.locator('.empty .file-mark')).toBeHidden()
  await expect(page.locator('.source-split')).toBeInViewport({ ratio: 1 })
  await expect(page.locator('.paste-source')).toBeInViewport({ ratio: 1 })
  await page.locator('.source-split .dropdown-toggle').click()
  await expect(page.getByRole('menuitem')).toBeInViewport({ ratio: 1 })
  await page.keyboard.press('Escape')
  await page.setViewportSize({ width: 950, height: 692 })
  await expect(page.locator('.empty .file-mark')).toBeVisible()
})

test('pasted images outside the pixel budget never reach the preview or draft', async ({ page }) => {
  await launch(page, { android: false })
  await page.evaluate(() => {
    const header = new DataView(new ArrayBuffer(24))
    header.setUint32(0, 0x89504e47)
    header.setUint32(4, 0x0d0a1a0a)
    header.setUint32(8, 13)
    header.setUint32(12, 0x49484452)
    header.setUint32(16, 12000)
    header.setUint32(20, 12000)
    const clipboardData = new DataTransfer()
    clipboardData.items.add(new File([header.buffer], 'large.png', { type: 'image/png' }))
    document.dispatchEvent(new ClipboardEvent('paste', { clipboardData }))
  })
  await expect(page.locator('dialog .alert')).toBeVisible()
  await expect(page.locator('dialog img')).toHaveCount(0)
  expect(await page.evaluate(() => window.driver.requests.some(r => r.action === 'addContent'))).toBe(false)
})

test('Bluetooth fallback task reflects automatic LAN recovery and supports manual retry', async ({ page }) => {
  await launch(page, {
    android: false,
    tasks: [{
      id: 'bt-task',
      peerId: 'abc025-01',
      stage: 'sending',
      canCancel: true,
      canPause: true,
      route: 'bluetooth',
      carrier: 'rfcomm',
      upgradeCandidates: [{ path: 'lan' }],
      active: {
        name: '阅读笔记.pdf',
        peer: '书房电脑',
        bytes: 1200000,
        size: 4800000,
        incoming: false,
        index: 1,
        count: 1,
        phase: 'sending',
      },
    }],
  })
  await page.locator('.task-line').click()
  await expect(page.locator('.task-route')).toHaveText('蓝牙')
  const upgrade = page.getByRole('button', { name: '切换至局域网' })
  await expect(upgrade).toBeVisible()
  await upgrade.click()
  await expect(page.locator('.task-route')).toHaveText('局域网')
  await expect(upgrade).toHaveCount(0)
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({
    action: 'upgradeRoute',
    id: 'abc025-01',
    path: 'lan',
  })
})
