// Embedded in the CLI and executed by Node.js from the caller's directory.
const fs = require('node:fs');

async function main() {
  const measure = process.argv[1] === 'measure';
  const liveSteps = measure && process.argv[2] === 'live-steps';
  let chromium;
  try {
    ({ chromium } = require('playwright-core'));
  } catch {
    throw new Error('install playwright-core in the current project to run a browser scenario');
  }
  const scenario = JSON.parse(fs.readFileSync(0, 'utf8'));
  const browser = await chromium.launch({ executablePath: process.env.HORDE_CHROMIUM_PATH });
  try {
    const durations = [];
    let failed = false;
    const page = await browser.newPage({ userAgent: scenario.userAgent, locale: scenario.locale });
    page.setDefaultTimeout(scenario.timeoutMs ?? 30000);
    for (const [index, step] of scenario.steps.entries()) {
      const start = performance.now();
      try {
        if (step.action === 'goto') {
          const response = await page.goto(step.url, { waitUntil: 'domcontentloaded' });
          if (response && !response.ok()) throw new Error('HTTP ' + response.status());
        } else if (step.action === 'wait_url') {
          await page.waitForURL(url => url.href === step.url, { waitUntil: 'domcontentloaded' });
        } else {
          const scope = step.frame ? page.frameLocator('css=' + step.frame) : page;
          const element = scope.locator('css=' + step.selector);
          if (step.action === 'click_if_visible') {
            try {
              await element.waitFor({ state: 'visible', timeout: 3000 });
            } catch (error) {
              if (error.name !== 'TimeoutError') throw error;
              if (!await element.isVisible()) continue;
            }
            try {
              if (step.activation === 'enter') {
                await element.press('Enter');
              } else {
                await element.click();
              }
            } catch (error) {
              if (error.name !== 'TimeoutError' || await element.isVisible()) throw error;
            }
          }
          if (step.action === 'click') {
            if (step.dismiss_with) {
              const dismiss = page.locator('css=' + step.dismiss_with);
              await page.addLocatorHandler(dismiss, () => dismiss.click());
              try {
                await element.click();
              } finally {
                await page.removeLocatorHandler(dismiss);
              }
            } else {
              await element.click();
            }
          }
          if (step.action === 'fill') await element.fill(step.value);
          if (step.action === 'wait_visible') await element.waitFor({ state: 'visible' });
        }
      } catch (error) {
        if (measure) {
          failed = true;
          break;
        }
        // Playwright diagnostics can include credentials, URL parameters and page text.
        const reason = /^HTTP [0-9]{3}$/.test(error.message) ? error.message :
          error.name === 'TimeoutError' ? 'timed out after 30s' : 'browser action failed';
        throw new Error(`step ${index + 1} (${step.action}): ${reason}`);
      } finally {
        if (measure) {
          const micros = Math.round((performance.now() - start) * 1000);
          durations.push(micros);
          if (liveSteps) console.log(JSON.stringify([index, micros, failed]));
        }
      }
    }
    if (measure) {
      console.log(JSON.stringify({ durations, failed }));
      return;
    }
    console.log(`Completed ${scenario.steps.length} browser steps.`);
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error instanceof SyntaxError ? 'Invalid browser scenario JSON.' : error.message);
  process.exitCode = 1;
});
