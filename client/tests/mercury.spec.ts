import { expect, test } from '@playwright/test'
import { launch, files } from './contract'

test('short-edge dock rotates with window, draft stays intact', async ({ page }, info) => {
  await launch(page, { files })
  for (const [width, height] of [[950, 692], [390, 844], [320, 568], [725, 360], [390, 380], [340, 380], [430, 932]]) {
    await page.setViewportSize({ width, height })
    await expect(page.getByText('3 个文件')).toBeVisible()
    const box = (await page.getByRole('navigation').boundingBox())!
    const bounds = (await page.locator('main').boundingBox())!
    expect(box.width < box.height).toBe(width > height)
    if (width > height) expect(box.x).toBeLessThan(width / 10)
    else expect(box.y).toBeGreaterThan(bounds.y + bounds.height - 1)
    expect(await page.evaluate(() => {
      const main = document.querySelector('main')!
      return document.documentElement.scrollWidth <= window.innerWidth && main.scrollWidth <= main.clientWidth
    })).toBe(true)
    if (width === 340 && height === 380) {
      const last = (await page.getByRole('button', {name:'发送至 Kindle Scribe'}).boundingBox())!
      expect(last.y + last.height).toBeLessThanOrEqual(bounds.y + bounds.height)
    }
    await page.screenshot({ path: info.outputPath(width + 'x' + height + '.png') })
  }
  await page.emulateMedia({ colorScheme: 'dark' })
  await page.screenshot({ path: info.outputPath('night.png') })
})

for (const android of [false, true]) {
  test(`${android ? 'Android' : 'Windows'} header stacks the editable name only in narrow windows`, async ({ page }, info) => {
    const name = 'W'.repeat(48)
    await launch(page, { android, name })
    const rename = page.getByRole('button', { name: '修改本机名称 ' + name })
    const settings = page.getByRole('button', { name: '应用设置' })
    const controls = page.getByRole('group', { name: '窗口控制' })
    await expect(rename).toBeVisible()
    const product = process.env.MERCURY_DISTRIBUTION === '1' ? 'Mercury' : 'Mercury Dev'
    await expect(page.locator('.word')).toHaveText(product)
    await expect(page).toHaveTitle(product)
    await expect(page.getByRole('navigation')).toHaveAccessibleName(product)
    await expect(page.locator('header img')).toHaveCount(0)
    await expect(controls).toHaveCount(android ? 0 : 1)
    await expect(page.locator('header[data-tauri-drag-region]')).toHaveCount(android ? 0 : 1)
    for (const [width, height] of [[950,692], [600,760], [411,600], [390,844], [320,568], [480,320], [601,440], [340,380]]) {
      await page.setViewportSize({ width, height })
      const word = (await page.locator('.word').boundingBox())!
      const edit = (await rename.boundingBox())!
      const pencil = (await rename.locator('svg').boundingBox())!
      const prefs = (await settings.boundingBox())!
      const nav = (await page.getByRole('navigation').boundingBox())!
      expect(prefs.x).toBeGreaterThan(word.x + word.width)
      if (!android && width <= 410) expect(prefs.y).toBeCloseTo(edit.y)
      else expect(prefs.y).toBeLessThan(word.y + word.height)
      expect(pencil.x + pencil.width).toBeLessThanOrEqual(prefs.x)
      if (!android) {
        const caption = (await controls.boundingBox())!
        expect(caption.x).toBeGreaterThan(word.x + word.width)
        expect(word.x).toBeGreaterThanOrEqual(18)
        expect(word.y).toBeGreaterThanOrEqual(4)
        if (width === 950) {
          await expect(page.locator('.word')).toHaveCSS('font-size', '45px')
          expect(word.x).toBeGreaterThanOrEqual(30)
          expect(word.y).toBeGreaterThanOrEqual(10)
        }
        if (width > 410) {
          expect(caption.x).toBeGreaterThanOrEqual(prefs.x + prefs.width)
          expect(prefs.y + prefs.height / 2).toBeCloseTo(caption.height / 2)
        } else {
          expect(prefs.y).toBeGreaterThanOrEqual(caption.height)
        }
        expect(caption.x + caption.width).toBeCloseTo(width)
        expect(caption.y).toBe(0)
        expect(await page.evaluate(({ x, y, width, height }) =>
          document.elementFromPoint(x + width / 2, y + height / 2)
            ?.hasAttribute('data-tauri-drag-region'), word)).toBe(true)
      }
      expect(edit.height).toBeGreaterThanOrEqual(44)
      if (width <= 600) {
        expect(edit.x).toBeCloseTo(word.x)
        expect(edit.y).toBeGreaterThanOrEqual(word.y + word.height)
        expect(edit.y + edit.height).toBeLessThanOrEqual(nav.y)
      } else {
        expect(edit.x).toBeGreaterThan(word.x + word.width)
        expect(edit.y).toBeCloseTo(prefs.y)
      }
      if (width === 320) await page.screenshot({ path: info.outputPath('long-header.png') })
    }
    await rename.locator('svg').click()
    await expect(page.getByRole('textbox')).toHaveValue(name)
    await page.getByRole('textbox').fill('书桌')
    await page.getByRole('textbox').press('Enter')
    await page.getByRole('button', { name: '修改本机名称 书桌' }).click()
    await expect(page.getByRole('textbox')).toHaveValue('书桌')
    await page.keyboard.press('Escape')
    await settings.click()
    await expect(page.getByRole('heading', { name: '应用设置' })).toBeVisible()
  })
}

test('Windows caption stays usable in a modal and follows external resize', async ({ page }, info) => {
  await launch(page, { android: false, name: '书桌电脑', files })
  const button = (name: string) => page.getByRole('button', { name, exact: true })
  await page.screenshot({ path: info.outputPath('windows.png') })
  await button('最大化').click()
  await button('还原').click()
  await page.evaluate(() => {
    window.driver.maximized = true
    window.dispatchEvent(new Event('resize'))
  })
  await expect(button('还原')).toBeVisible()
  await page.setViewportSize({ width: 340, height: 380 })
  await page.emulateMedia({ colorScheme: 'dark' })
  await expect(button('发送至 Kindle Scribe')).toBeInViewport({ ratio: 1 })
  await page.screenshot({ path: info.outputPath('compact.png') })
  await button('修改本机名称 书桌电脑').click()
  await page.screenshot({ path: info.outputPath('modal.png') })
  await button('还原').click()
  await button('最小化').click()
  await button('关闭窗口').click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(button('最大化')).toBeVisible()
  expect(await page.evaluate(() => window.driver.windowActions)).toEqual([
    'toggle_maximize', 'toggle_maximize', 'toggle_maximize', 'minimize', 'close',
  ])
})

test('narrow notices clear the editable name', async ({page}) => {
  await page.setViewportSize({width:390,height:844})
  await launch(page, {error:'cancel_receive'})
  const notice = page.getByRole('status')
  await expect(notice).toBeVisible()
  const bottom = (await page.locator('header').boundingBox())!
  expect((await notice.boundingBox())!.y).toBeGreaterThanOrEqual(bottom.y + bottom.height)
})

test('add, remove and navigate without recipients', async ({ page }, info) => {
  await launch(page, { peers: [] })
  await page.screenshot({ path: info.outputPath('empty.png') })
  await page.getByRole('button', { name: '选择文件', exact: true }).click()
  await page.getByRole('button', { name: '添加文件' }).click()
  await page.getByText('2 个文件').click()
  await page.getByRole('button', { name: '移除 阅读笔记.pdf' }).click()
  await page.getByRole('button', { name: '配对设备' }).click()
  await expect(page.getByText('未发现设备')).toBeVisible()
  await page.getByRole('button', { name: '传输', exact: true }).click()
  await expect(page.getByText('旅行手记.pdf').first()).toBeVisible()
})

test('only a saved receipt ends a transfer', async ({ page }, info) => {
  await launch(page, { files })
  await page.getByText('3 个文件').click()
  await page.screenshot({ path: info.outputPath('expanded.png') })
  await page.getByRole('button', { name: '发送至 书房电脑' }).click()
  await expect(page.locator('.task-line progress')).toHaveAttribute('value', '50')
  await page.locator('.task-line').click()
  await expect(page.locator('.task-detail')).toContainText('1 / 3')
  await page.evaluate(() => {
    window.driver.running().active!.bytes = 4800000
    window.driver.notify()
  })
  await expect(page.locator('.task-line progress')).toHaveAttribute('value', '100')
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在发送/)
  await page.evaluate(() => {
    window.driver.running().active!.phase = 'awaitingReceipt'
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/等待对方确认保存/)
  await expect(page.getByText('已发送')).toHaveCount(0)
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.history = s.files.map(file => ({
      ...file, peer: '书房电脑', incoming: false, time: Date.now(), status: 'sent',
    }))
    s.files = []
    s.tasks = []
    s.completions = [{ id: 'batch-out', name: '3 个文件', peer: '书房电脑', incoming: false,
      total: 3, files: s.history }]
    window.driver.notify()
  })
  await expect(page.getByText('已发送至')).toBeVisible()
  await expect(page.locator('.gallery-files button')).toHaveCount(3)
  await page.getByText('完成').click()
  await expect(page.getByText('选择文件')).toBeVisible()
})

test('Android batch waits and completes even when its history arrives before idle', async ({ page }) => {
  await launch(page, { android: true, files: [files[0]] })
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.tasks = [{ id: 'receive', stage: 'awaiting_transfer', canCancel: true, active: {
      name: '2 个文件', peer: '书房电脑', incoming: true,
      phase: 'waiting', size: 240, bytes: 0, index: null, count: 2 } }]
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/等待接收/)
  await expect(page.locator('.task-detail')).toHaveCount(0)
  await expect(page.getByText('0%', { exact: true })).toHaveCount(0)
  await page.evaluate(() => {
    const s = window.driver.snapshot
    Object.assign(window.driver.running().active!, { phase: 'receiving', name: '第二份.txt', index: 2, bytes: 120, size: 120 })
    s.history = [{ id: 'received-2', name: '第二份.txt', peer: '书房电脑', incoming: true,
      size: 120, time: Date.now(), status: 'received' }]
    window.driver.notify()
  })
  await expect(page.getByText('第二份.txt')).toBeVisible()
  await page.locator('.task-line').click()
  await expect(page.locator('.task-detail')).toContainText('2 / 2')
  await page.evaluate(() => {
    window.driver.running().active!.phase = 'verifying'
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在校验并保存/)
  await expect(page.locator('.gallery')).toHaveCount(0)
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.snapshot.completions = [{ id: 'batch-in', name: '2 个文件', peer: '书房电脑', incoming: true,
      total: 2, files: [{id:'a', name:'第一份.txt', size:120},{id:'b',name:'第二份.txt',size:120}] }]
    window.driver.notify()
  })
  await expect(page.getByText('接收自')).toBeVisible()
  await expect(page.locator('.gallery-files button')).toHaveCount(2)
  await page.getByRole('button', { name: '完成' }).click()
  await expect(page.getByText('阅读笔记.pdf')).toBeVisible()

  await page.getByRole('button', { name: '发送至 书房电脑' }).click()
  await page.evaluate(() => {
    Object.assign(window.driver.running().active!, { phase: 'waiting', bytes: 0 })
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/等待对方接收/)
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.tasks = []
    s.error = 'declined_kept'
    window.driver.notify()
  })
  await expect(page.getByRole('status')).toHaveText('对方已拒绝接收')
  await expect(page.getByText('阅读笔记.pdf')).toBeVisible()
})

test('batch preparation and approval display the total until a file becomes active', async ({ page }) => {
  await launch(page, { android: true, tasks: [{ id: 'batch', canCancel: true, stage: 'preparing',
    active: { name: '2 个文件', peer: '书房电脑', incoming: false,
      phase: 'preparing', size: 240, bytes: 0, index: null, count: 2 } }] })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在准备文件/)
  await expect(page.locator('.task-line')).toHaveAccessibleName(/2 个文件.*0%/)
  await expect(page.locator('.task-detail')).toHaveCount(0)
  await page.evaluate(() => {
    window.driver.running().active!.phase = 'waiting'
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/等待对方接收/)
  await expect(page.locator('.task-line')).toHaveAccessibleName(/2 个文件.*0%/)
  await expect(page.locator('.task-detail')).toHaveCount(0)
  await page.evaluate(() => {
    Object.assign(window.driver.running().active!, { phase: 'negotiatingFile', name: '第一份.txt', index: 1, size: 120 })
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/已同意接收，正在协商文件传输/)
  await expect(page.getByText('等待对方接收')).toHaveCount(0)
  await page.evaluate(() => {
    window.driver.running().active!.phase = 'openingPipe'
    window.driver.notify()
  })
  await expect(page.getByText('第一份.txt')).toBeVisible()
  await page.locator('.task-line').click()
  await expect(page.locator('.task-detail')).toContainText('1 / 2')
})

test('a cancelled batch cannot turn an earlier saved item into batch success', async ({ page }) => {
  await launch(page, { tasks: [{ id: 'receive', canCancel: true, stage: 'receiving',
    active: { name: '第二份.txt', peer: '书房电脑', incoming: true,
      phase: 'receiving', size: 120, bytes: 66, index: 2, count: 2 } }] })
  await page.evaluate(() => {
    const state = window.driver.snapshot
    window.driver.running().active!.phase = 'cancelling'
    window.driver.running().canCancel = false
    state.history = [{ id: 'received-1', name: '第一份.txt', peer: '书房电脑', incoming: true,
      size: 120, time: Date.now(), status: 'received' }]
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在取消/)
  await page.locator('.task-line').click()
  await expect(page.getByRole('button', {name: '取消接收'})).toBeDisabled()
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.notify()
  })
  await expect(page.getByText('选择文件')).toBeVisible()
  await expect(page.locator('.gallery')).toHaveCount(0)
})

test('rename and manage trusted peers', async ({ page }, info) => {
  await launch(page)
  await page.getByRole('button', { name: /修改本机名称/ }).click()
  const input = page.getByRole('textbox')
  await input.fill('机'.repeat(17))
  await input.press('Enter')
  await expect(page.getByRole('alert')).toContainText('名称过长')
  await input.fill(' 茶室 ')
  await input.press('Enter')
  await expect(page.getByText('茶室')).toBeVisible()
  await page.getByRole('button', { name: '设备', exact: true }).click()
  await page.screenshot({ path: info.outputPath('devices.png') })
  await page.getByText('Kindle Scribe').click()
  await page.getByRole('switch').click()
  await expect(page.getByRole('switch')).toBeChecked()
  await page.getByText('忘记设备').click()
  await expect(page.getByText(/对方离线时会保留配对/)).toBeVisible()
  await page.getByRole('button', { name: '忘记', exact: true }).click()
  await expect(page.getByText('待解除配对')).toBeVisible()
  await page.getByText('Kindle Scribe').click()
  await expect(page.getByRole('switch')).toHaveCount(0)
  await page.getByRole('button', { name: '立即重试' }).click()
  await page.evaluate(() => {
    const state = window.driver.snapshot
    state.peers = state.peers.filter(p => !p.forgetPending)
    window.driver.notify()
  })
  await expect(page.getByText('Kindle Scribe')).toHaveCount(0)
})

test('pair from files, accept leading zero PIN, never send automatically', async ({ page }) => {
  await launch(page, { files })
  await page.getByRole('button', { name: '设备', exact: true }).click()
  await page.getByText('客厅平板').click()
  await expect(page.getByText('123 456')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.prompt = { kind: 'pin', message: '客厅平板', id: 'pin' }
    window.driver.notify()
  })
  await page.getByRole('textbox').fill('001234')
  await expect(page.getByRole('textbox')).toHaveAttribute('type', 'text')
  await expect(page.getByRole('textbox')).toHaveValue('001234')
  await page.getByRole('dialog').getByText('配对', { exact: true }).click()
  await expect(page.getByRole('button', { name: '发送至 客厅平板' })).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests.some(r => r.action === 'send'))).toBe(false)
})


for (const android of [true, false]) {
  test((android ? 'Android' : 'Windows') + ' deletes only the selected receipt after confirmation', async ({ page }) => {
    await page.setViewportSize({ width: 340, height: 700 })
    const item = { ...files[0], time: Date.now(), peer: '书房电脑', incoming: true,
      status: 'received', deletable: true, folder: !android, shareable: android }
    await launch(page, { android, history: [item, { ...item, id: 'sent', incoming: false, status: 'sent', deletable: false, folder: false }] })
    await page.getByRole('button', { name: '记录', exact: true }).click()
    if (!android) {
      await page.getByRole('button', { name: /打开保存文件夹/ }).click()
      expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'openFolder', id: item.id })
    }
    const remove = page.getByRole('button', { name: /^删除文件 / })
    await expect(remove).toHaveCount(1)
    await remove.click()
    await page.getByText('取消', { exact: true }).click()
    expect(await page.evaluate(() => window.driver.requests.some(r => r.action === 'deleteReceived'))).toBe(false)
    await remove.click()
    await page.getByText('确认删除文件').click()
    await expect(page.getByText('已删除', { exact: true })).toBeVisible()
    await expect(page.getByText('已发送', { exact: true })).toBeVisible()
    await expect(remove).toHaveCount(0)
    expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'deleteReceived', id: item.id })
  })
}

test('connection stage changes and bytes update before receipt', async ({ page }) => {
  await launch(page, { tasks: [{ id: 'connect', stage: 'verifying_device', active: null, canCancel: true }] })
  await expect(page.getByText('正在验证设备')).toBeVisible()
  await page.evaluate(() => {
    window.driver.running().active = {name:'demo.txt',peer:'Scribe',bytes:250000,size:1000000,index:1,count:2,incoming:false,phase:'sending'}
    window.driver.notify()
  })
  await expect(page.locator('.task-line progress')).toHaveAttribute('value', '25')
  await page.evaluate(() => {
    window.driver.running().active!.bytes = 740000
    window.driver.notify()
  })
  await expect(page.locator('.task-line progress')).toHaveAttribute('value', '74')
  await expect(page.locator('.task-line')).toHaveText('demo.txt')
  await page.evaluate(() => {
    window.driver.running().active!.phase = 'reconnecting'
    window.driver.notify()
  })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在重新连接/)
  await expect(page.locator('.task-line progress')).toHaveAttribute('value', '74')
  await expect(page.locator('[data-signal=waiting]')).toHaveCount(1)
  await expect(page.getByText('已发送')).toHaveCount(0)
  await page.locator('.task-line').click()
  await page.getByRole('button', {name: '取消发送'}).click()
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'cancel', id: 'connect' })
})

test('state changes refresh on notification and coalesce while a read is pending', async ({ page }) => {
  await page.clock.install()
  await launch(page)
  await page.clock.fastForward(5_000)
  expect(await page.evaluate(() => window.driver.snapshotReads)).toBe(0)

  await page.evaluate(() => {
    const driver = window.driver
    driver.holdNextSnapshot = true
    driver.snapshot.tasks = [{ id: 'check', stage: 'verifying_device', active: null, canCancel: true }]
    driver.notify()
  })
  await expect.poll(() => page.evaluate(() => !!window.driver.releaseSnapshot)).toBe(true)
  await page.evaluate(() => {
    const driver = window.driver
    driver.snapshot.prompt = { id: 'pin', kind: 'pin', message: 'enter_code' }
    driver.notify()
    driver.notify()
    driver.releaseSnapshot!()
  })
  await expect(page.getByRole('dialog')).toBeVisible()
  expect(await page.evaluate(() => window.driver.snapshotReads)).toBe(2)
})

test('a delayed snapshot cannot reopen a cancelled pipe', async ({ page }) => {
  await launch(page, { tasks: [{ id: 'pipe', stage: 'opening', canCancel: true,
    active: { name: 'empty.txt', peer: '书房电脑', incoming: false,
      phase: 'openingPipe', size: 0, bytes: 0, index: 1, count: 1 } }] })
  await expect(page.locator('.task-line')).toHaveAccessibleName(/正在建立传输通道/)
  await page.evaluate(() => {
    const driver = window.driver
    driver.holdNextSnapshot = true
    driver.running().active!.phase = 'sending'
    driver.notify()
  })
  await expect.poll(() => page.evaluate(() => !!window.driver.releaseSnapshot)).toBe(true)
  await page.locator('.task-line').click()
  await page.getByRole('button', {name: '取消发送'}).click()
  await expect(page.getByText('选择文件')).toBeVisible()
  await page.evaluate(async () => {
    window.driver.releaseSnapshot!()
    await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
  })
  await expect(page.getByText('选择文件')).toBeVisible()
  await expect(page.locator('.task-line')).toHaveCount(0)
})

test('a coalesced empty transfer needs no progress sample or history inference', async ({ page }) => {
  await launch(page)
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.snapshot.completions = [{ id: 'empty', name: 'empty.txt', peer: '书房电脑', incoming: true,
      total: 1, files: [{id:'h',name:'empty.txt',size:0}] }]
    window.driver.notify()
  })
  await expect(page.getByText('接收自')).toBeVisible()
  await expect(page.getByText('empty.txt')).toBeVisible()
  await page.getByRole('button', { name: '完成' }).click()
  await page.evaluate(() => window.driver.notify())
  await expect(page.getByText('选择文件')).toBeVisible()
})

test('a receipt survives unrelated draft files and a history warning until acknowledged', async ({ page }) => {
  await launch(page, { files: [files[2]] })
  await page.getByRole('button', { name: '记录', exact: true }).click()
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.tasks = []
    s.completions = [{ id: 'saved', name: '图册.pdf', peer: '书房电脑', incoming: false,
      total: 1, files: [{id:'h',name:'图册.pdf',size:0}] }]
    s.error = 'history_failed'
    window.driver.notify()
  })
  await expect(page.getByRole('main', {name: '记录'})).toBeVisible()
  await page.getByRole('button', {name: '传输', exact:true}).click()
  await expect(page.getByText('已发送至')).toBeVisible()
  await expect(page.getByRole('alert')).toContainText('无法保存记录')
  await page.getByRole('button', { name: '关闭提示' }).click()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(page.getByText('书单.txt')).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'dismissCompletion', id: 'saved' })
  expect(await page.evaluate(() => window.driver.snapshot.completions)).toHaveLength(0)
})

test('registration and the last notification recover after transient IPC failure without polling', async ({ page }) => {
  await page.clock.install()
  await launch(page, {}, true)
  await page.evaluate(() => {
    window.driver.failedReads = 1
    window.driver.snapshot.tasks = []
    window.driver.snapshot.completions = [{ id: 'final', name: 'end.txt', peer: 'pc', incoming: true,
      total: 1, files: [{id:'h',name:'end.txt',size:0}] }]
    window.driver.notify()
  })
  await expect(page.getByText('end.txt')).toBeVisible()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await page.clock.fastForward(10_000)
  expect(await page.evaluate(() => window.driver.snapshotReads)).toBe(2)
})

test('a stalled snapshot cannot hold the final receipt or overwrite it after retry', async ({ page }) => {
  await page.clock.install()
  await launch(page)
  await page.evaluate(() => {
    const d = window.driver
    d.holdNextSnapshot = true
    d.snapshot.tasks = [{ id: 'first', stage: 'verifying_device', active: null, canCancel: true }]
    d.notify()
  })
  await expect.poll(() => page.evaluate(() => !!window.driver.releaseSnapshot)).toBe(true)
  await page.evaluate(() => {
    window.driver.snapshot.tasks = []
    window.driver.snapshot.completions = [{ id: 'receipt', name: 'done.pdf', peer: 'pc', incoming: true,
      total: 1, files: [{id:'h',name:'done.pdf',size:0}] }]
    window.driver.notify()
  })
  await page.clock.fastForward(5_001)
  await page.clock.runFor(200)
  await expect(page.getByText('done.pdf')).toBeVisible()
  await page.evaluate(() => window.driver.releaseSnapshot!())
  await page.clock.runFor(100)
  await expect(page.getByText('done.pdf')).toBeVisible()
  await expect(page.getByRole('alert')).toHaveCount(0)
  expect(await page.evaluate(() => window.driver.snapshotReads)).toBe(2)
})

test('a late cancel response cannot block cancellation of the next operation', async ({ page }) => {
  await launch(page, { android: false,
    tasks: [{ id: 'first', stage: 'preparing_direct', active: null, canCancel: true }] })
  await page.evaluate(() => { window.driver.holdAction = 'cancel' })
  const cancel = page.getByRole('button', { name: '取消', exact: true })
  await cancel.click()
  await expect.poll(() => page.evaluate(() => !!window.driver.releaseAction)).toBe(true)
  await page.evaluate(() => {
    window.driver.snapshot.tasks = [{ id: 'second', stage: 'connecting', active: null, canCancel: false }]
    window.driver.notify()
  })
  await expect(page.getByRole('status')).toHaveText('正在连接')
  await expect(cancel).toBeDisabled()
  await page.evaluate(() => {
    window.driver.running().canCancel = true
    window.driver.notify()
  })
  await cancel.click()
  await expect(page.getByText('选择文件')).toBeVisible()
  await expect(page.getByText('选择文件')).toBeEnabled()
  await page.evaluate(() => window.driver.releaseAction!())
  await expect(page.getByText('选择文件')).toBeEnabled()
  expect(await page.evaluate(() => window.driver.requests.filter(r => r.action === 'cancel'))).toEqual([
    { action: 'cancel', id: 'first' }, { action: 'cancel', id: 'second' },
  ])
})

test('an incoming prompt replaces local edits and accepts a response while the old reply is in flight', async ({ page }) => {
  await launch(page)
  await page.getByRole('button', { name: /修改本机名称/ }).click()
  await page.evaluate(() => {
    window.driver.holdAction = 'respond'
    window.driver.snapshot.prompt = { id: 'a', kind: 'confirm', message: '第一台设备' }
    window.driver.notify()
  })
  await page.getByText('拒绝').click()
  await expect.poll(() => page.evaluate(() => !!window.driver.releaseAction)).toBe(true)
  await page.evaluate(() => {
    window.driver.snapshot.prompt = { id: 'b', kind: 'confirm', message: '第二台设备' }
    window.driver.notify()
  })
  await expect(page.getByText('第二台设备')).toBeVisible()
  await page.getByText('允许').click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
  await page.evaluate(() => window.driver.releaseAction!())
  await expect(page.getByText('选择文件')).toBeEnabled()
  expect(await page.evaluate(() => window.driver.requests.filter(r => r.action === 'respond'))).toEqual([
    { action: 'respond', id: 'a', value: 'no' }, { action: 'respond', id: 'b', value: 'yes' },
  ])
})

test('Android incoming offer, outgoing share and history clear', async ({ page }, info) => {
  await page.setViewportSize({ width: 390, height: 844 })
  await launch(page, {
    history: [{ ...files[0], time: Date.now(), incoming: true, status: 'received', peer: '书房电脑', shareable: true }],
    prompt: { kind: 'receive', peer: '书房电脑', count: 3, size: 6012000, message: files.map(f => f.name).join('\n'), id: 'batch' },
  })
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.screenshot({ path: info.outputPath('receive.png') })
  await page.getByText('全部接收').click()
  await page.getByRole('button', { name: '记录', exact: true }).click()
  await page.screenshot({ path: info.outputPath('history.png') })
  await page.getByRole('button', { name: '分享 阅读笔记.pdf' }).click()
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'share', id: 'note-1' })
  await page.getByRole('button', { name: '清空记录' }).click()
  await page.getByRole('dialog').getByText('清空', { exact: true }).click()
  await expect(page.getByText('暂无记录')).toBeVisible()
})

test('Android share switches from history and blocks unreadable files', async ({ page }) => {
  await launch(page)
  await page.getByRole('button', { name: '记录', exact: true }).click()
  await page.evaluate(files => {
    window.driver.snapshot.files = [{ ...files[0], missing: true }, files[1]]
    window.driver.notify()
  }, files)
  await expect(page.getByText('无法读取')).toBeVisible()
  await expect(page.getByRole('button', { name: /发送至/ })).toHaveCount(0)
  await page.getByRole('button', { name: '移除 阅读笔记.pdf' }).click()
  await expect(page.getByRole('button', { name: /发送至/ })).toHaveCount(2)
})

test('Windows drag and drop, cancel, identity de-duplication', async ({ page }) => {
  const p = { name: '同名设备', id: 'a00123', online: true, paired: true, auto: false }
  await launch(page, { android: false, peers: [p, p, { ...p, id: 'b00456' }] })
  await page.evaluate(() => window.driver.drag('enter', ['example.pdf']))
  await expect(page.locator('.dragging')).toContainText('添加文件')
  await page.evaluate(() => window.driver.drag('drop', ['example.pdf']))
  await expect(page.locator('.dragging')).toHaveCount(0)
  await expect(page.getByRole('button', { name: /发送至/ })).toHaveCount(2)
  expect(await page.evaluate(() => window.driver.requests.some(r => (r as { action: string }).action === 'add'))).toBe(false)
  await page.getByText('B00456').click()
  await page.locator('.task-line').click()
  await page.getByRole('button', {name: '取消发送'}).click()
  await expect(page.locator('.task-line')).toHaveCount(0)
  await expect(page.getByRole('button', { name: /发送至/ })).toHaveCount(2)
})

test('long file names and peer names stay within a narrow window', async ({ page }, info) => {
  await page.setViewportSize({ width: 320, height: 568 })
  const long = '书目整理与批注'.repeat(8) + '.pdf'
  const name = '工作与学习专用电脑'.repeat(2)
  await launch(page, {
    name, files: [{ ...files[0], name: long }],
    peers: [{ id: '876543', name, online: true, paired: true, auto: false }],
  })
  await page.getByText(long).click()
  await expect(page.getByRole('button', { name: '移除 ' + long })).toBeVisible()
  expect(await page.evaluate(() => {
    const main = document.querySelector('main')!
    return main.scrollWidth <= main.clientWidth
  })).toBe(true)
  await page.screenshot({ path: info.outputPath('long.png') })
})

test('explicit reject and error dismissal do not discard the draft', async ({ page }) => {
  await launch(page, {
    files,
    prompt: { id: 'accept', kind: 'confirm', message: '与平板配对？' },
  })
  await page.getByText('拒绝').click()
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({
    action: 'respond', id: 'accept', value: 'no',
  })
  await page.evaluate(() => {
    window.driver.snapshot.error = 'device_offline'
    window.driver.notify()
  })
  await expect(page.getByRole('alert')).toContainText('设备已离线')
  await page.getByRole('button', { name: '关闭提示' }).click()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await expect(page.getByText('3 个文件')).toBeVisible()
})

test('neutral, success and error notices use distinct semantics and colours', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light' })
  await launch(page, { error: 'cancel_receive' })
  await expect(page.locator('.notice.info')).toHaveCSS('background-color', 'rgb(238, 238, 235)')
  await expect(page.getByRole('status')).toContainText('已取消接收')
  await page.evaluate(() => {
    window.driver.snapshot.error = 'paired_ok'
    window.driver.notify()
  })
  await expect(page.locator('.notice.success')).toHaveCSS('background-color', 'rgb(227, 243, 232)')
  await page.evaluate(() => {
    window.driver.snapshot.error = 'paired_disconnected'
    window.driver.notify()
  })
  await expect(page.getByRole('status')).toContainText('已配对，连接中断')
  await expect(page.getByRole('alert')).toHaveCount(0)
  await page.evaluate(() => {
    window.driver.snapshot.error = 'history_failed'
    window.driver.notify()
  })
  await expect(page.getByRole('alert')).toHaveCSS('background-color', 'rgb(249, 237, 233)')
  await page.getByRole('button', { name: '关闭提示' }).click()
  await expect(page.locator('.notice')).toHaveCount(0)
})

test('settings and diagnostic events persist without file names or pairing codes', async ({ page }, info) => {
  await page.setViewportSize({width:390, height:844})
  await launch(page, { files })
  const open = page.getByRole('button', {name:'应用设置'})
  await open.click()
  await expect(page.getByText('1.1.5')).toBeVisible()
  await expect(page.getByText('保存位置')).toHaveCount(0)
  await page.screenshot({path:info.outputPath('panel-phone.png')})
  await page.getByRole('button', {name:'授予权限'}).click()
  await expect(page.getByText('已授权')).toBeVisible()
  const logging = page.getByRole('switch', {name:'记录诊断日志'})
  await expect(logging).not.toBeChecked()
  await logging.click()
  await page.getByRole('button', {name:'关闭设置'}).click()
  await page.getByRole('button', {name:'设备',exact:true}).click()
  await page.getByText('客厅平板').click()
  await expect(page.getByText('123 456')).toBeVisible()
  await page.reload()
  await open.click()
  await expect(logging).toBeChecked()
  await page.getByText('查看日志').click()
  await expect(page.getByText('Pairing started')).toBeVisible()
  const events = await page.evaluate(() => localStorage.getItem('test-journal'))
  expect(events).not.toMatch(/阅读笔记|客厅平板|123456|abc025|我的手机/)
  await page.getByText('清空日志').click()
  await page.getByText('确认清空').click()
  await expect(page.getByText('暂无日志')).toBeVisible()
  await logging.click()
  await expect(logging).not.toBeChecked()
})

for (const android of [true, false]) {
  test('paused diagnostics filter and export without false success, android=' + android, async ({ page }) => {
    await page.setViewportSize(android ? {width: 350, height: 640} : {width: 950, height: 692})
    await launch(page, { android })
    await page.evaluate(() => localStorage.setItem('test-journal', JSON.stringify({
      enabled: false,
      entries: [
        { seq: 2, time: Date.now(), task: 1, elapsedMs: 106, level: 'warning', message: 'Wi-Fi Direct group disconnected',
          failure: { source: 'Discovery::connect', message: 'I/O: <network>\nconnection refused',
            ioKind: 'ConnectionRefused', osCode: 10061, causes: ['raw ' + 'x'.repeat(160)] } },
        { seq: 1, time: Date.now(), task: 1, elapsedMs: 0, level: 'info', message: 'Connecting' },
      ],
    })))
    await page.getByRole('button', { name: '应用设置' }).click()
    await page.getByText('查看日志').click()
    await expect(page.getByText('Connecting')).toBeVisible()
    await page.getByText('仅看异常').click()
    await expect(page.getByText('Connecting')).toHaveCount(0)
    await expect(page.getByText('Task #1 · +106 ms')).toBeVisible()
    const error = page.locator('.log pre')
    await expect(error).toContainText('I/O: <network>')
    await expect(error).toContainText('osCode=10061')
    expect(await error.evaluate(e => e.scrollWidth <= e.clientWidth)).toBe(true)
    const save = page.getByRole('button', { name: /导出日志包/ })
    await save.click()
    await expect(page.getByText('日志包已保存，共 2 条记录')).toBeVisible()
    await page.evaluate(() => { window.driver.exportResult = 'cancel' })
    await save.click()
    await expect(save).toBeEnabled()
    await expect(page.getByText(/日志包已保存/)).toHaveCount(0)
    await page.evaluate(() => { window.driver.exportResult = 'fail' })
    await save.click()
    await expect(page.getByText('日志包写入失败')).toBeVisible()
    await page.getByText('清空日志').click()
    await page.getByRole('button', {name:'取消',exact:true}).click()
    await expect(page.getByText('Wi-Fi Direct group disconnected')).toBeVisible()
    await page.getByText('清空日志').click()
    await page.getByText('确认清空').click()
    await expect(save).toHaveCount(0)
  })
}

test('Windows panel exposes system actions and keeps navigation on short edge',async ({page},info) => {
  await page.setViewportSize({width:950,height:692})
  await launch(page, {android:false})
  await page.getByRole('button',{name:'应用设置'}).click()
  const open = page.getByRole('switch', { name: '接收后打开文件夹' })
  await expect(open).not.toBeChecked()
  await open.click()
  await expect(open).toBeChecked()
  await open.click()
  await expect(open).not.toBeChecked()
  await expect(page.getByText('无线设备权限')).toBeVisible()
  await expect(page.getByText('防火墙与网络保护')).toBeVisible()
  await expect(page.getByRole('button', { name: '语言 · 跟随系统' })).toBeVisible()
  const location = page.getByRole('button',{name:/保存位置/})
  const reset = page.getByRole('button',{name:'恢复默认'})
  const standard = 'C:\\Users\\Alex\\Downloads\\Mercury'
  await expect(location).toContainText(standard)
  await page.screenshot({path:info.outputPath('panel-windows.png')})
  await location.click()
  await expect(location).toContainText(standard)
  await expect(reset).toHaveCount(0)
  const chosen = 'D:\\我的资料\\' + 'long-folder-'.repeat(8)
  await page.evaluate(value => { window.driver.pickedFolder = value }, chosen)
  await location.click()
  await expect(location).toContainText(chosen)
  await expect(reset).toBeVisible()
  expect(await location.evaluate(node => node.scrollWidth <= node.clientWidth)).toBe(true)
  await page.keyboard.press('Escape')
  await page.getByRole('button',{name:'应用设置'}).click()
  await expect(location).toContainText(chosen)
  await reset.click()
  await expect(location).toContainText(standard)
  await expect(reset).toHaveCount(0)
  await page.keyboard.press('Escape')
  await expect(page.getByRole('main',{name:'传输'})).toBeVisible()
})
