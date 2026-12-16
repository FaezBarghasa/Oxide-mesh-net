import { test, expect } from '@playwright/test';
import path from 'path';

const SHOT_DIR = process.env.OXIDE_SHOT_DIR || '/tmp/oxide-ui-shots';

test.describe('Oxide-UI Responsive & Visual Verification', () => {
  test('desktop 1440x900 has zero horizontal overflow and renders topology', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(`file://${path.join(SHOT_DIR, '02_dashboard_topology.html')}`);

    await expect(page.getByText('OXIDE MESH')).toBeVisible();
    await expect(page.getByText('Live Mesh Topology')).toBeVisible();

    const overflow = await page.evaluate(() => {
      return document.documentElement.scrollWidth > window.innerWidth;
    });
    expect(overflow).toBeFalsy();
  });

  test('mobile 375x812 fits cleanly with zero horizontal overflow', async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 812 });
    await page.goto(`file://${path.join(SHOT_DIR, '02_dashboard_topology.html')}`);

    await expect(page.getByText('100.64.0.42').first()).toBeVisible();

    const overflow = await page.evaluate(() => {
      return document.documentElement.scrollWidth > window.innerWidth;
    });
    expect(overflow).toBeFalsy();
  });
});
