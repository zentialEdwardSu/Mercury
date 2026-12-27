import { expect, test } from '@playwright/test'
import type { HistoryEntry } from '../src/model'
import { launch } from './contract'

function records(count: number): HistoryEntry[] {
  return Array.from({ length: count }, (_, i) => ({
    id: 'receipt-' + i, name: '记录-' + i + '.txt', peer: '书房电脑',
    time: Date.UTC(2026, 0, i < 36 ? 2 : 1, 12), size: 42, incoming: true,
    status: 'received', copyable: true, deletable: true,
  }))
}

test('fast history scrolling follows the latest snapshot and preserves receipt actions', async ({ page }) => {
  await page.setViewportSize({ width: 350, height: 380 })
  const history = records(110)
  await launch(page, { android: true, history })
  await page.getByRole('button', { name: '记录', exact: true }).click()
  const main = page.getByRole('main', { name: '记录' })
  const rows = main.locator('ol > li')
  const scrollToEnd = () => main.evaluate(el => {
    for (const position of [1, 0.7, 0.95, 1]) el.scrollTop = el.scrollHeight * position
  })
  await expect(rows).toHaveCount(36)
  await expect(main.getByRole('button', { name: /查看更多|显示更多|Show more/ })).toHaveCount(0)
  await scrollToEnd()
  await expect(rows).toHaveCount(72)

  // A new first receipt shifts the observed last row during a live transfer.
  await page.evaluate(() => {
    const entries = window.driver.snapshot.history
    entries.unshift({ ...entries[0], id: 'new', name: '刚收到.txt' })
    window.driver.notify()
  })
  await expect(rows.first()).toContainText('刚收到.txt')
  await expect(rows).toHaveCount(72)
  await scrollToEnd()
  await expect(rows).toHaveCount(108)
  await scrollToEnd()
  await expect(rows).toHaveCount(111)
  await expect(main.locator('h2')).toHaveCount(2)
  await expect(rows.locator('.entry-file > bdi')).toHaveText(['刚收到.txt', ...history.map(entry => entry.name)])

  await rows.last().locator('.entry').click({ button: 'right' })
  await rows.last().getByRole('button', { name: '添加到剪贴板' }).click()
  await rows.last().getByRole('button', { name: /^删除文件 / }).click()
  await rows.last().getByRole('button', { name: '确认删除文件' }).click()
  await expect(rows.last()).toContainText('已删除')
  const requests = await page.evaluate(() => window.driver.requests)
  expect(requests).toContainEqual({ action: 'copyReceived', id: 'receipt-109' })
  expect(requests).toContainEqual({ action: 'deleteReceived', id: 'receipt-109' })
})

test('history fills a resized or zoomed viewport and starts fresh after clearing', async ({ page }) => {
  const history = records(88)
  await launch(page, { android: false, history })
  await page.getByRole('button', { name: '记录', exact: true }).click()
  const rows = page.locator('.history li')
  await expect(rows).toHaveCount(36)
  await page.setViewportSize({ width: 1100, height: 3400 })
  await expect(rows).toHaveCount(72)
  await page.locator('.history').evaluate(el => { el.style.zoom = '50%' })
  await expect(rows).toHaveCount(history.length)

  await page.setViewportSize({ width: 620, height: 360 })
  await page.evaluate(() => {
    window.driver.snapshot.history = []
    window.driver.notify()
  })
  await expect(page.getByText('暂无记录')).toBeVisible()
  await page.evaluate(entries => {
    window.driver.snapshot.history = entries
    window.driver.notify()
  }, history)
  await expect(rows).toHaveCount(36)
})
