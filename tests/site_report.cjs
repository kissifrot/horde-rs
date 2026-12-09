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
    const input = panel.locator('[data-before]');
    const after = panel.locator('[data-after]');
    async function open(data, field = input) {
      await field.setInputFiles({ name: 'local.json', mimeType: 'application/json', buffer: Buffer.from(JSON.stringify(data)) });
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
    const beforeGroup = { ...group, partial: false, grunts: 1, reporting_grunts: 1 };
    const otherSite = { ...beforeGroup, country: 'FR' }; // The same site label exists in two countries.
    const before = { ...report, partial: false, phases: [
      { ...phase, name: 'Peak', sites: [otherSite, beforeGroup], countries: [beforeGroup] },
      { ...phase, name: 'Before only' }
    ] };
    const changed = { ...beforeGroup, steps: [
      { ...beforeGroup.steps[1], name: 'New step' },
      { ...beforeGroup.steps[0], completed: 20, failed: 6, failure_rate_percent: 30, p95_ms: 100, mean_ms: 72 },
    ] };
    const current = { ...before, phases: [
      { ...phase, name: 'After only' },
      { ...phase, name: 'Peak', sites: [changed, { ...otherSite, reporting_grunts: 0, partial: true }], countries: [changed] },
    ] };
    await open(before);
    await open(current, after);
    await panel.locator('[data-remove-after]').waitFor();
    await panel.locator('[data-phase]').selectOption({ label: 'Peak' });
    await panel.locator('[data-step]').selectOption('steps');
    assert((await rows.allTextContents()).some(s => s.includes('New step') && !s.includes('+')));
    await panel.locator('[data-regressions]').check();
    for (const grouping of ['sites', 'countries']) {
      await panel.locator('[data-level]').selectOption(grouping);
      assert.equal(await rows.count(), 1);
      const cells = await rows.first().locator('td').allTextContents();
      assert.equal(cells[0], 'Peak');
      assert(cells[1].includes('CA'));
      assert.equal(cells[2], 'Cart');
      assert(cells.includes('2/8 → 6/20'));
      assert(cells.includes('25 → 30 (+5 pt)'));
      assert(cells.includes('75 → 100 (+25 ms)'));
      assert(cells.includes('62 → 72 (+10 ms)'));
      assert.equal(await rows.first().getAttribute('class'), 'has-regression');
    }
    const minP95 = panel.locator('[data-p95-threshold]');
    const minFailure = panel.locator('[data-failure-threshold]');
    // Cart increased by 25 ms and 5 points. Each threshold qualifies independently.
    for (const grouping of ['sites', 'countries']) {
      await panel.locator('[data-level]').selectOption(grouping);
      await minP95.fill('25.1');
      await minFailure.fill('5.1');
      assert.equal(await rows.count(), 0);
      assert(await panel.locator('[data-empty]').isVisible());
      await minP95.fill('25');
      assert.equal(await rows.count(), 1);
      const finding = rows.first().locator('td').nth(3);
      assert.match(await finding.textContent(), /p95/);
      assert.doesNotMatch(await finding.textContent(), /More failures|échec/);
      await minP95.fill('26');
      await minFailure.fill('5');
      assert.equal(await rows.count(), 1);
      assert.doesNotMatch(await finding.textContent(), /p95/);
      assert.match(await finding.textContent(), /More failures|échec/);
    }
    await minFailure.fill('-1');
    assert(await panel.locator('[data-threshold-error]').isVisible());
    assert(await panel.locator('.report-scroll').isHidden());
    await minFailure.fill('');
    assert(await panel.locator('[data-threshold-error]').isVisible());
    await minFailure.fill('1');
    assert(await panel.locator('[data-threshold-error]').isHidden());
    await panel.locator('[data-regressions]').uncheck();
    await panel.locator('[data-level]').selectOption('sites');
    const incomplete = rows.filter({ hasText: 'FR / Montréal' }).filter({ hasText: 'Cart' });
    assert.equal(await incomplete.count(), 1);
    assert(!(await incomplete.textContent()).includes('(+'));
    assert.equal(await panel.locator('img').count(), 0);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await panel.locator('[data-remove-after]').click();
    assert.equal(await after.inputValue(), '');
    assert(await panel.locator('[data-results]').isVisible());
    assert(await minP95.isHidden());
    const meanOnly = { ...beforeGroup, steps: beforeGroup.steps.map(s => ({ ...s, mean_ms: 999 })) };
    await open({ ...before, phases: [{ ...phase, name: 'Peak', sites: [meanOnly], countries: [meanOnly] }] }, after);
    await panel.locator('[data-remove-after]').waitFor();
    await minP95.fill('0');
    await minFailure.fill('0');
    await panel.locator('[data-regressions]').check();
    assert.equal(await rows.count(), 0);
    const fractional = structuredClone(before);
    fractional.phases[0].countries[0].steps[0].failure_rate_percent = 25.2;
    await open(fractional, after);
    await panel.locator('[data-remove-after]').waitFor();
    await panel.locator('[data-level]').selectOption('countries');
    await minFailure.fill('0.2');
    await panel.locator('[data-regressions]').check();
    assert.equal(await rows.count(), 1);
    await open({ ...current, scenario: 'basket-v2' }, after);
    await panel.locator('[role=status]').filter({ hasText: 'basket-v2' }).waitFor();
    await open({ ...current, scenario: null, budget_unit: 'requests' }, after);
    await panel.locator('[role=status]').filter({ hasText: /same workload unit|même unité/ }).waitFor();
    assert(await panel.locator('[data-results]').isVisible());
    await panel.locator('[data-clear]').click();
    assert(await after.isDisabled());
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
