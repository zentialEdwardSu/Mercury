import { expect, test } from '@playwright/test'
import { files, launch } from './contract'

for (const android of [false, true]) {
  test.describe(android ? 'Android controls' : 'Windows controls', () => {
    test.use({ hasTouch: android, viewport: android ? { width: 390, height: 844 } : { width: 950, height: 692 } })
    test('one split picker and one clipboard circle on the home and draft views', async ({ page }) => {
      await launch(page, { android })
      const choose = page.locator('.draft-sources .primary')
      const arrow = page.getByRole('button', { name: '更多文件选项' })
      const paste = page.locator('.paste-source')
      const folder = page.getByRole('menuitem', { name: '发送文件夹' })
      for (const adding of [false, true]) {
        await expect(choose).toHaveText(adding ? '添加文件' : '选择文件')
        await expect(page.locator('.draft-sources button:visible')).toHaveCount(3)
        const main = (await choose.boundingBox())!
        const circle = (await paste.boundingBox())!
        expect(circle.width).toBe(circle.height)
        expect(circle.height).toBe(main.height)
        expect(circle.y).toBe(main.y)
        await expect(paste).toHaveCSS('background-color', 'rgb(30, 30, 32)')
        if (android) await arrow.tap()
        else await arrow.click()
        await expect(folder).toBeInViewport({ ratio: 1 })
        const split = page.locator('.source-split')
        await expect(split).toHaveCSS('border-radius', '14px 14px 0px 0px')
        const menu = page.getByRole('menu')
        await expect(menu).toHaveCSS('border-radius', '0px 0px 14px 14px')
        await expect(menu).toHaveCSS('background-color', await split.evaluate(el => getComputedStyle(el).backgroundColor))
        const bounds = (await split.boundingBox())!
        const popup = (await page.getByRole('menu').boundingBox())!
        expect([popup.x, popup.width]).toEqual([bounds.x, bounds.width])
        expect(popup.y - bounds.y - bounds.height).toBeCloseTo(0)
        if (adding) {
          if (android) await folder.tap()
          else await folder.click()
        } else {
          await page.locator('main').click({ position: { x: 10, y: 16 } })
          await expect(folder).toBeHidden()
          await expect(split).toHaveCSS('border-radius', '50px')
          await choose.click()
        }
      }
      await expect(folder).toBeHidden()
      await page.locator('.bundle').click()
      await expect(page.locator('.files')).toContainText('旅行/照片/01.jpg')
      await arrow.press('ArrowDown')
      await expect(folder).toBeFocused()
      await page.keyboard.press('Escape')
      await expect(folder).toBeHidden()
      await expect(page.locator('.files')).toBeVisible()
      await paste.click()
      await expect(page.locator('dialog textarea')).toBeVisible()
      await expect(page.locator('dialog h1:visible')).toHaveCount(0)
      expect(await page.evaluate(() => window.driver.requests.map(r => r.action).filter(a => a.startsWith('pick'))))
        .toEqual(['pick', 'pickFolder'])
    })
    test('expanded draft feathers the clipped edge and releases scrolling after removal', async ({page}) => {
      await launch(page, { android, files: Array.from({ length: 7 }, (_, i) => ({
        ...files[0], id: String(i), name: i === 0 ? '很长的文件名'.repeat(40) + '.pdf' : i + '.pdf',
      })) })
      await page.locator('.bundle').click()
      const list = page.locator('.files')
      const name = list.locator('li bdi').first()
      await expect(name).toHaveCSS('white-space', 'nowrap')
      await expect(name).toHaveCSS('overflow', 'hidden')
      await expect(name).toHaveCSS('text-overflow', 'ellipsis')
      expect(await name.evaluate(el => el.scrollWidth > el.clientWidth && el.scrollHeight === el.clientHeight)).toBe(true)
      await expect(name).toHaveAttribute('title', '很长的文件名'.repeat(40) + '.pdf')
      const columns = await list.locator('li').evaluateAll(rows => rows.slice(0, 2).map(row =>
        Array.from(row.querySelectorAll('.measure, button'), el => el.getBoundingClientRect().right)))
      expect(columns[0]).toEqual(columns[1])
      await expect(list.locator('li').first().locator('button')).toBeInViewport({ratio: 1})
      await expect(list).toHaveAttribute('data-below', '')
      await expect(list).not.toHaveAttribute('data-above', '')
      await expect(list).toHaveCSS('mask-image', /linear-gradient/)
      await expect(list).toHaveCSS('scrollbar-width', 'none')
      expect(await list.evaluate(el => el.clientHeight / el.querySelector('li')!.offsetHeight)).toBe(4.5)
      await list.evaluate(el => { el.scrollTop = el.scrollHeight })
      await expect(list).toHaveAttribute('data-above', '')
      await expect(list).not.toHaveAttribute('data-below', '')
      for (let i=0; i<3; i++) await list.locator('button').last().click()
      await expect(list.locator('li')).toHaveCount(4)
      await expect(list).toHaveCSS('mask-image', 'none')
    })
  })
}
