import { expect, test } from '@playwright/test'
import { launch, files } from './contract'
import { messages, translator } from '../src/messages'
import { noticeTone } from '../src/diagnostics'

test('every translation preserves parameters and every native outcome keeps its severity', () => {
  for (const [en, zh] of Object.values(messages)) {
    expect(en).not.toMatch(/\p{Script=Han}/u)
    expect(zh.length).toBeGreaterThan(0)
    expect(en.includes('{}')).toBe(zh.includes('{}'))
  }
  const en = translator('en')
  const zh = translator('zh-CN')
  expect(en.message('pair_with:书房:A$&')).toBe('Pair with 书房:A$&?')
  expect(zh.message('pair_with:书房:A$&')).toBe('与 书房:A$& 配对？')
  expect(zh.message('connect_failed:I/O: network down')).toBe('连接未成功，请重新选择设备\nI/O: network down')
  expect(en.fileLabel('received')).toBe('received')
  expect(zh.fileLabel('/batch/12')).toBe('12 个文件')
  expect(en.fileLabel('/batch/12')).toBe('12 files')
  expect(noticeTone('reselect:手记.pdf')).toBe('info')
  expect(noticeTone('unpaired')).toBe('success')
  expect(noticeTone('history_failed')).toBe('error')
})

for (const android of [true, false]) {
  test('instant language change, persistence, history and diagnostics on ' + (android ? 'Android' : 'Windows'), async ({page}, info) => {
    await page.setViewportSize(android ? { width: 350, height: 640 } : { width: 950, height: 692 })
    await launch(page, {
      android, files, history: [{...files[0], status: 'received', incoming: true, time: Date.now(), peer: '书房电脑', shareable: android }],
    })
    const settings = page.locator('.preferences-toggle')
    await settings.click()
    const choice = page.locator('.language-choice .dropdown-toggle')
    await expect(choice).toHaveText('跟随系统')
    await expect(page.locator('select')).toHaveCount(0)
    await choice.click()
    await expect(page.getByRole('menuitemradio', { checked: true })).toHaveText('跟随系统')
    await page.getByRole('menuitemradio', { name: 'English' }).click()
    await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible()
    await expect(page.locator('html')).toHaveAttribute('lang', 'en')
    if (android) await expect(page.getByText('Notifications, Nearby devices')).toBeVisible()
    else await expect(page.getByRole('button', { name: 'Minimize' })).toBeVisible()
    await expect(page.locator('main')).toBeVisible()
    expect(await page.locator('main').evaluate(node => node.scrollWidth <= node.clientWidth)).toBe(true)
    await page.screenshot({path: info.outputPath('settings-en.png')})
    await page.getByRole('button', { name: 'History', exact: true }).click()
    await expect(page.getByText('Received', { exact: true })).toBeVisible()
    await expect(page.getByText('阅读笔记.pdf')).toBeVisible()
    await page.reload()
    await expect(page.getByText('3 files')).toBeVisible()
    await page.evaluate(() => localStorage.setItem('test-journal', JSON.stringify({
      enabled: true, entries: [{seq: 1, level: 'info', time: Date.now(), message: 'Pairing started' }],
    })))
    await settings.click()
    await expect(choice).toHaveText('English')
    await page.getByRole('button', { name: /View log/ }).click()
    await expect(page.getByText('Pairing started')).toBeVisible()
    await choice.click()
    await page.getByRole('menuitemradio', { name: '简体中文' }).click()
    await expect(page.getByRole('heading', { name: '应用设置' })).toBeVisible()
    await expect(page.getByText('Pairing started')).toBeVisible()
    await page.getByRole('button', { name: '记录', exact: true }).click()
    await expect(page.getByText('已接收', { exact: true })).toBeVisible()
    if (android) {
      await page.getByRole('button', { name: '分享 阅读笔记.pdf' }).click()
      expect(await page.evaluate(() => window.driver.requests)).toContainEqual({action: 'share', id: 'note-1'})
    }
  })
}

for (const locale of ['zh-TW', 'fr-FR']) {
  test.describe('system locale ' + locale, () => {
    test.use({ locale })
    test('uses Simplified Chinese for Chinese locales, English otherwise', async ({page}) => {
      await launch(page)
      const chinese = locale.startsWith('zh')
      await expect(page.locator('html')).toHaveAttribute('lang', chinese ? 'zh-CN' : 'en')
      await expect(page.getByText(chinese ? '选择文件' : 'Choose files')).toBeVisible()
      await page.locator('.preferences-toggle').click()
      const choice = page.locator('.language-choice .dropdown-toggle')
      await choice.click()
      await page.getByRole('menuitemradio', { name: chinese ? 'English' : '简体中文' }).click()
      await expect(page.locator('html')).toHaveAttribute('lang', chinese ? 'en' : 'zh-CN')
      await choice.click()
      await page.getByRole('menuitemradio').first().click()
      await expect(page.locator('html')).toHaveAttribute('lang', chinese ? 'zh-CN' : 'en')
    })
  })
}

test('receiving a file named like an event preserves the name and the draft', async ({page}) => {
  await page.setViewportSize({ width: 320, height: 568 })
  await launch(page, {
    files,
    peers: [{ id: '012345678', name: '', paired: true, online: true, auto: false }],
  })
  await page.locator('.preferences-toggle').click()
  await page.locator('.language-choice .dropdown-toggle').click()
  await page.getByRole('menuitemradio', { name: 'English' }).click()
  await page.getByRole('button', { name: 'Close settings' }).click()
  await expect(page.getByText('Paired · 012345')).toBeVisible()
  await page.evaluate(() => {
    window.driver.snapshot.prompt = {id: 'one', kind: 'receive', peer: 'sent', message: 'received', count: 1}
    window.driver.notify()
  })
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByText('received', { exact: true })).toBeVisible()
  await expect(dialog.getByText('sent', { exact: true })).toBeVisible()
  await dialog.getByRole('button', { name: 'Decline' }).click()
  await expect(page.getByText('3 files')).toBeVisible()
})

test('language dropdown traverses choices and Escape only closes the popup', async ({page}) => {
  await page.setViewportSize({width: 950, height: 692})
  await launch(page, {android:false})
  await page.locator('.preferences-toggle').click()
  const choice = page.locator('.language-choice .dropdown-toggle')
  await choice.press('ArrowDown')
  const options = page.getByRole('menuitemradio')
  await expect(options).toHaveCount(3)
  await expect(options.first()).toBeFocused()
  await expect(options.last()).toBeInViewport({ratio: 1})
  const menu = page.getByRole('menu')
  const checkJoin = async (above: boolean) => {
    await expect(menu).toHaveCSS('border-radius', above ? '14px 14px 0px 0px' : '0px 0px 14px 14px')
    await expect(choice).toHaveCSS('border-radius', above ? '0px 0px 14px 14px' : '14px 14px 0px 0px')
    const button = (await choice.boundingBox())!
    const popup = (await menu.boundingBox())!
    expect([popup.x, popup.width]).toEqual([button.x, button.width])
    expect(above ? button.y - popup.y - popup.height : popup.y - button.y - button.height).toBeCloseTo(0)
    const outline = await menu.evaluate(el => {
      const style = getComputedStyle(el, '::before')
      return parseFloat(style.height) + parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth)
    })
    expect(outline).toBeCloseTo(button.height + popup.height)
  }
  await checkJoin(false)
  await page.setViewportSize({width: 340, height: 380})
  await checkJoin(true)
  await page.keyboard.press('ArrowUp')
  await expect(options.last()).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(options).toHaveCount(0)
  await expect(choice).toHaveText('跟随系统')
  await choice.press('ArrowDown')
  await expect(options.first()).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('Enter')
  await expect(choice).toHaveText('English')
  await expect(page.locator('html')).toHaveAttribute('lang', 'en')
})
