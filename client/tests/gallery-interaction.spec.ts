import { expect, test } from '@playwright/test'
import type { Completion } from '../src/model'
import { files, launch } from './contract'

const items: Completion[] = [
  { id: 'note', name: 'note.txt', peer: 'Phone', incoming: true, total: 1,
    files: [{ id: 'saved-1', name: 'note.txt', size: 12, copyable: true, folder: true }] },
  { id: 'batch', name: '/batch/3', peer: 'Computer', incoming: true, total: 3, files },
  { id: 'out', name: 'sent.pdf', peer: 'Tablet', incoming: false, total: 1,
    files: [{ id: 'sent-1', name: 'sent.pdf', size: 80 }] },
]

test('a single receipt has large icon actions and no new transfer or navigation controls', async ({ page }) => {
  await launch(page, { completions: [items[0]] })
  const gallery = page.locator('.gallery')
  await expect(gallery.locator('.gallery-arrow, .gallery-edit')).toHaveCount(0)
  await expect(gallery.getByRole('button', { name: '新建传输' })).toHaveCount(0)
  for (const name of ['打开', '在文件夹中显示', '添加到剪贴板']) {
    const button = gallery.getByRole('button', { name, exact: true })
    await expect(button).toHaveText('')
    await expect(button).toHaveAttribute('title', name)
    await expect(button.locator('svg')).toBeVisible()
    const bounds = (await button.boundingBox())!
    expect(Math.min(bounds.width, bounds.height)).toBeGreaterThanOrEqual(52)
  }
  await gallery.getByRole('button', { name: '打开', exact: true }).click()
  await expect(gallery).toHaveCount(0)
  expect(await page.evaluate(() => window.driver.requests)).toContainEqual({ action: 'openReceived', id: 'saved-1' })
})

test('existing draft stays editable and gallery navigation preserves the selected file', async ({ page }) => {
  await launch(page, { files: [files[0]], completions: items })
  const previous = page.getByRole('button', { name: '上一个任务' })
  const next = page.getByRole('button', { name: '下一个任务' })
  await expect(previous).toBeDisabled()
  await next.click()
  await page.locator('.gallery-files').getByRole('button', { name: files[1].name }).click()
  await next.click()
  await expect(next).toBeDisabled()
  await expect(page.locator('.gallery-actions')).toHaveCount(0)
  await previous.click()
  await expect(page.locator('.gallery h1')).toHaveText(files[1].name)
  await previous.press('ArrowLeft')
  await expect(page.locator('.gallery h1')).toHaveText('note.txt')
  await page.locator('.gallery-edit').click()
  await expect(page.locator('.draft')).toContainText(files[0].name)
  expect(await page.evaluate(() => window.driver.snapshot.completions)).toHaveLength(3)
})

test('Windows pointer drag and both wheel axes switch tasks without activating a thumbnail', async ({ page }) => {
  await launch(page, { android: false, completions: items })
  const heading = page.locator('.gallery h1')
  const first = (await page.locator('.gallery-strip button').first().boundingBox())!
  await page.mouse.move(first.x + first.width / 2, first.y + 24)
  await page.mouse.down()
  await page.mouse.move(first.x - 30, first.y + 26, { steps: 7 })
  await page.mouse.up()
  await expect(heading).toHaveText(files[0].name)
  await page.locator('.gallery-files').hover()
  await page.mouse.wheel(100, 0)
  await expect(heading).toHaveText(files[0].name)
  await page.locator('.gallery-strip').hover()
  await page.mouse.wheel(0, 120)
  await expect(heading).toHaveText('sent.pdf')
  await page.locator('.gallery-strip').hover()
  await page.mouse.wheel(-120, 0)
  await expect(heading).toHaveText(files[0].name)
  await page.locator('.gallery-strip button').first().click()
  await expect(heading).toHaveText('note.txt')
})

test.describe('Android task swipes', () => {
  test.use({ hasTouch: true, viewport: { width: 360, height: 760 } })
  test('horizontal swipes switch tasks and the file strip remains independent', async ({ page }) => {
    await launch(page, { android: true, completions: items })
    const heading = page.locator('.gallery h1')
    const input = await page.context().newCDPSession(page)
    async function swipe(selector: string, direction: number) {
      const box = (await page.locator(selector).boundingBox())!
      const y = Math.round(box.y + box.height / 2)
      const x = Math.round(box.x + box.width / 2)
      await input.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [{ x: x - direction * 60, y }] })
      for (const distance of [-30, 0, 30, 60]) {
        await input.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: [{ x: x + direction * distance, y }] })
      }
      await input.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] })
    }
    await swipe('.gallery-result', -1)
    await expect(heading).toHaveText(files[0].name)
    await page.locator('.gallery-files button').nth(1).tap()
    await expect(heading).toHaveText(files[1].name)
    await swipe('.gallery-files', -1)
    await expect(heading).toHaveText(files[1].name)
    await swipe('.gallery-strip', 1)
    await expect(heading).toHaveText('note.txt')
    await input.detach()
  })
})
