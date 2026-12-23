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
    await expect(page.locator('.word')).toHaveText('Mercury')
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
        if (width === 950) await expect(page.locator('.word')).toHaveCSS('font-size', '45px')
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
  await launch(page, {error:'已取消接收'})
  const notice = page.getByRole('status')
  await expect(notice).toBeVisible()
  const bottom = (await page.locator('header').boundingBox())!
  expect((await notice.boundingBox())!.y).toBeGreaterThanOrEqual(bottom.y + bottom.height)
})

test('add, remove and navigate without recipients', async ({ page }, info) => {
  await launch(page, { peers: [] })
  await page.screenshot({ path: info.outputPath('empty.png') })
  await page.getByRole('button', { name: '选择文件' }).click()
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
  await expect(page.getByText('50%')).toBeVisible()
  await expect(page.getByText('1/3')).toBeVisible()
  await page.evaluate(() => { window.driver.snapshot.active!.bytes = 4800000 })
  await expect(page.getByText('100%')).toBeVisible()
  await expect(page.getByText('已发送')).toHaveCount(0)
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.active = null
    s.history = s.files.map(file => ({
      ...file, peer: '书房电脑', incoming: false, time: Date.now(), status: '已发送',
    }))
    s.files = []
  })
  await expect(page.getByText('已发送')).toBeVisible()
  await expect(page.getByText('3 个文件')).toBeVisible()
  await page.getByText('完成').click()
  await expect(page.getByText('选择文件')).toBeVisible()
})

test('Android batch waits and completes even when its history arrives before idle', async ({ page }) => {
  await launch(page, { android: true, files: [files[0]] })
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.busy = true
    s.active = { name: '2 个文件', peer: '书房电脑', incoming: true,
      phase: 'waiting', size: 240, bytes: 0, index: 1, count: 2 }
  })
  await expect(page.getByText('等待接收', { exact: true })).toBeVisible()
  await expect(page.getByText('0%', { exact: true })).toHaveCount(0)
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.active = { ...s.active!, phase: 'receiving', name: '第二份.txt', index: 2, bytes: 120, size: 120 }
    s.history = [{ id: 'received-2', name: '第二份.txt', peer: '书房电脑', incoming: true,
      size: 120, time: Date.now(), status: '已接收' }]
  })
  await expect(page.getByText('第二份.txt')).toBeVisible()
  await expect(page.getByText('2/2')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.busy = false
    window.driver.snapshot.active = null
  })
  await expect(page.getByRole('heading', { name: '已接收' })).toBeVisible()
  await expect(page.getByText('2 个文件', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: '完成' }).click()
  await expect(page.getByText('阅读笔记.pdf')).toBeVisible()

  await page.getByRole('button', { name: '发送至 书房电脑' }).click()
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.active = { ...s.active!, phase: 'waiting', bytes: 0 }
    s.busy = true
  })
  await expect(page.getByText('等待对方接收')).toBeVisible()
  await page.evaluate(() => {
    const s = window.driver.snapshot
    s.active = null
    s.busy = false
    s.error = '对方已拒绝接收，待发文件已保留'
  })
  await expect(page.getByRole('status')).toContainText('对方已拒绝接收')
  await expect(page.getByText('阅读笔记.pdf')).toBeVisible()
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
  await page.getByRole('button', { name: '忘记', exact: true }).click()
  await expect(page.getByText('Kindle Scribe')).toHaveCount(0)
})

test('pair from files, accept leading zero PIN, never send automatically', async ({ page }) => {
  await launch(page, { files })
  await page.getByRole('button', { name: '设备', exact: true }).click()
  await page.getByText('客厅平板').click()
  await expect(page.getByText('123 456')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.prompt = { kind: 'pin', message: '客厅平板', id: 'pin' }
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
      status: '已接收', deletable: true, folder: !android, shareable: android }
    await launch(page, { android, history: [item, { ...item, id: 'sent', incoming: false, status: '已发送', deletable: false, folder: false }] })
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
  await launch(page, { busy: true, stage: '正在验证设备' })
  await expect(page.getByText('正在验证设备')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.active = {name:'demo.txt',peer:'Scribe',bytes:250000,size:1000000,index:1,count:2,incoming:false,phase:'sending'}
  })
  await expect(page.getByText('25%')).toBeVisible()
  await page.evaluate(() => { window.driver.snapshot.active!.bytes = 740000 })
  await expect(page.getByText('74%')).toBeVisible()
  await expect(page.locator('.progress-stats')).toContainText('/s')
  await expect(page.getByText('已发送')).toHaveCount(0)
})

test('Android incoming offer, outgoing share and history clear', async ({ page }, info) => {
  await page.setViewportSize({ width: 390, height: 844 })
  await launch(page, {
    history: [{ ...files[0], time: Date.now(), incoming: true, status: '已接收', peer: '书房电脑', shareable: true }],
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
  await expect(page.getByText('添加文件')).toBeVisible()
  await page.evaluate(() => window.driver.drag('drop', ['example.pdf']))
  await expect(page.getByRole('button', { name: /发送至/ })).toHaveCount(2)
  await page.getByText('B00456').click()
  await page.getByText('取消').click()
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
  await page.evaluate(() => { window.driver.snapshot.error = '设备已离线' })
  await expect(page.getByRole('alert')).toContainText('设备已离线')
  await page.getByRole('button', { name: '关闭提示' }).click()
  await expect(page.getByRole('alert')).toHaveCount(0)
  await expect(page.getByText('3 个文件')).toBeVisible()
})

test('neutral, success and error notices use distinct semantics and colours', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light' })
  await launch(page, { error: '已取消接收' })
  await expect(page.locator('.notice.info')).toHaveCSS('background-color', 'rgb(238, 238, 235)')
  await expect(page.getByRole('status')).toContainText('已取消接收')
  await page.evaluate(() => { window.driver.snapshot.error = '配对成功' })
  await expect(page.locator('.notice.success')).toHaveCSS('background-color', 'rgb(227, 243, 232)')
  await page.evaluate(() => { window.driver.snapshot.error = '无法保存记录' })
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
  await expect(page.getByText('开始配对')).toBeVisible()
  const events = await page.evaluate(() => localStorage.getItem('mercury.diagnostics.entries'))
  expect(events).not.toMatch(/阅读笔记|客厅平板|123456|abc025|我的手机/)
  await page.getByText('清空日志').click()
  await expect(page.getByText('暂无日志')).toBeVisible()
  await logging.click()
  await expect(logging).not.toBeChecked()
})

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
  await page.getByText('手动更新').click()
  await expect(page.getByText(/新版便携包/)).toBeVisible()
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
