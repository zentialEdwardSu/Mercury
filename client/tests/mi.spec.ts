import { expect, test } from '@playwright/test'
import { files, launch } from './contract'

test('Windows Xiaomi Share is opt-in and an independent recipient', async ({ page }) => {
  await launch(page, { android: false, miShare: 'off', files, peers: [] })
  await page.getByRole('button', { name: '应用设置' }).click()
  const toggle = page.getByRole('switch', { name: '小米互传' })
  await expect(toggle).not.toBeChecked()
  await expect(toggle).toHaveAccessibleDescription(/每批来件须手动确认/)
  await toggle.click()
  await expect(toggle).toBeChecked()
  await page.evaluate(() => {
    window.driver.snapshot.peers = [
      { id: 'mi:12345678', name: '小米手机', online: true, paired: false, auto: false, protocol: 'lyra' },
      { id: '12345678', name: '小米手机', online: true, paired: true, auto: true },
    ]
    window.driver.notify()
  })
  await page.getByRole('navigation').getByText('设备').click()
  const mi = page.locator('.device-row').filter({ hasText: '小米互传' })
  await expect(mi).toHaveCount(1)
  await expect(mi.getByRole('button')).toHaveCount(0)
  await page.getByRole('navigation').getByText('传输').click()
  await expect(page.locator('.recipients button')).toHaveCount(2)
  await page.locator('.recipients button').filter({ hasText: '小米互传' }).click()
  await expect.poll(() => page.evaluate(() => window.driver.requests.filter(r => r.action === 'send')))
    .toEqual([{ action: 'send', id: 'mi:12345678' }])
  await page.evaluate(() => {
    window.driver.snapshot.prompt = {
      kind: 'receive', protocol: 'lyra', id: 'offer-1', peer: '小米手机', message: '旅行手记.pdf', size: 4500, count: 1,
    }
    window.driver.notify()
  })
  await expect(page.getByText('小米互传 · 未验证的发送方')).toBeVisible()
  await page.getByRole('button', { name: '拒绝' }).click()
  await expect.poll(() => page.evaluate(() => window.driver.requests.filter(r => r.action === 'respond')))
    .toEqual([{ action: 'respond', id: 'offer-1', value: 'no' }])
})

test('a Xiaomi Share offer received while hidden is shown on restore and still needs consent', async ({ page }) => {
  await launch(page, { android: false, miShare: 'on' })
  await page.getByRole('button', { name: '应用设置' }).click()
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true })
    document.dispatchEvent(new Event('visibilitychange'))
  })
  await expect.poll(() => page.evaluate(() => window.driver.requests.at(-1)))
    .toEqual({ action: 'foreground', value: false })
  await page.evaluate(() => {
    window.driver.snapshot.prompt = {
      kind: 'receive', protocol: 'lyra', id: 'photo', peer: 'HyperOS', message: 'IMG_0123.jpg', size: 4500, count: 1,
    }
    window.driver.notify()
    Object.defineProperty(document, 'hidden', { configurable: true, value: false })
    document.dispatchEvent(new Event('visibilitychange'))
  })
  await expect(page.getByRole('dialog').getByText('IMG_0123.jpg')).toBeVisible()
  await expect(page.getByText('小米互传 · 未验证的发送方')).toBeVisible()
  expect(await page.evaluate(() => window.driver.requests.filter(r => r.action === 'respond'))).toEqual([])
  await page.getByRole('button', { name: '接收', exact: true }).click()
  await expect.poll(() => page.evaluate(() => window.driver.requests.filter(r => r.action === 'respond')))
    .toEqual([{ action: 'respond', id: 'photo', value: 'yes' }])
})

test('Android does not offer the Windows receiver', async ({ page }) => {
  await launch(page)
  await page.getByRole('button', { name: '应用设置' }).click()
  await expect(page.getByRole('switch', { name: '小米互传' })).toHaveCount(0)
})
