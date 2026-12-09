const assert = require('node:assert/strict');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { chromium } = require('playwright-core');

async function check(browser, filename, width) {
  const page = await browser.newPage({ viewport: { width, height: 900 } });
  try {
    await page.goto(pathToFileURL(path.resolve('site', filename)).href, { waitUntil: 'networkidle' });
    const requests = [];
    await page.route('https://**/*', route => route.abort());
    page.on('request', request => requests.push(request.url()));
    const panel = page.locator('#campaign-report');
    const input = panel.locator('[type=file]');
    async function open(data) {
      await input.setInputFiles({ name: 'local.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify(data)) });
    }
    const group = { country: 'CA', site: 'Montréal', grunts: 2, reporting_grunts: 1, partial: true,
      completed: 8, failed: 2, target_iterations_per_second: 4, iterations_per_second: 2,
      failure_rate_percent: 25, p95_ms: 80, steps: [
        { name: 'Cart', completed: 8, skipped: 0, failed: 2, failure_rate_percent: 25, p95_ms: 75, mean_ms: 62 },
        { name: 'Finish', completed: 0, skipped: 8, failed: 0, failure_rate_percent: null, p95_ms: null, mean_ms: null },
      ] };
    const unusualName = '<img src="https://invalid.example/test">';
    const phase = { name: unusualName, seconds: 4, rate: 4, regions: [], sites: [group], countries: [{ ...group, site: undefined }] };
    const report = { schema_version: 1, type: 'campaign', budget_unit: 'iterations', partial: true,
      scenario: 'basket', phases: [phase, { ...phase, name: 'Peak' }] };
    await open(report);
    const rows = panel.locator('tbody tr');
    await rows.first().waitFor();
    assert.equal(await rows.count(), 2);
    assert.equal(await rows.first().locator('td').first().textContent(), unusualName);
    assert.equal(await panel.locator('img').count(), 0);
    await panel.locator('[data-phase]').selectOption('1');
    await panel.locator('[data-level]').selectOption('countries');
    await panel.locator('[data-step]').selectOption('step:Finish');
    assert.deepEqual(await rows.first().locator('td').allTextContents(), ['Peak','CA','1/2','Finish','0','8','—','0','—','—']);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));

    await open({ ...report, phases: Array.from({ length: 51 }, (_, i) => ({ ...phase, name: String(i) })) });
    await panel.locator('[data-next]').click();
    assert.equal(await rows.count(), 1);
    assert.equal(await rows.first().locator('td').first().textContent(), '50');

    await open({ url: 'https://invalid.example', phases: [] });
    await panel.locator('[data-results]').waitFor({ state: 'hidden' });
    await panel.locator('[role=status]').filter({ hasText: 'version 1' }).waitFor();
    await open({ ...report, phases: [] });
    await panel.locator('[data-clear]').click();
    assert.equal(await input.inputValue(), '');
    assert.equal(await panel.locator('[role=status]').innerText(), '');
    assert.deepEqual(requests, []);
  } finally { await page.close(); }
}

(async () => {
  const browser = await chromium.launch({ executablePath: process.env.HORDE_CHROMIUM_PATH });
  try {
    await check(browser, 'fr.html', 320);
    await check(browser, 'index.html', 1440);
  } finally { await browser.close(); }
})().catch(error => { console.error(error); process.exitCode = 1; });
