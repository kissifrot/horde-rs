// Each frame represents five seconds of completed demo journeys. No traffic is sent.
(() => {
  const panel = document.querySelector('#campaign-replay');
  if (!panel) return;
  const fr = document.documentElement.lang === 'fr';
  const t = (en, french) => fr ? french : en;
  const labels = {
    signIn: t('Sign in', 'Se connecter'),
    add: t('Add to basket', 'Ajouter au panier'),
    check: t('Check basket', 'Vérifier le panier'),
  };
  const sites = [
    { name: 'Paris DC1', country: 'France', rate: 2, base: [60, 75, 35] },
    { name: 'Paris DC2', country: 'France', rate: 1, base: [65, 90, 40] },
    { name: 'Montréal', country: 'Canada', rate: 1, base: [80, 95, 55] },
  ];
  const steps = Object.keys(labels);
  // Additional mean latency (ms) in each of the four peak windows.
  const peakDelays = [[30, 75, 60, 40], [90, 220, 180, 130], [45, 70, 95, 60]];
  const phaseButtons = panel.querySelectorAll('[data-window]');
  const play = panel.querySelector('.replay-play');
  const slider = panel.querySelector('input[type=range]');
  const tbody = panel.querySelector('tbody');
  const number = new Intl.NumberFormat(fr ? 'fr' : 'en', { maximumFractionDigits: 1 });
  let frame = 0;
  let timer = null;

  function collect(windowIndex, byCountry) {
    const groups = new Map();
    const peak = windowIndex >= 2;
    sites.forEach((site, siteIndex) => {
      const key = byCountry ? site.country : site.name;
      if (!groups.has(key)) groups.set(key, steps.map(() => ({ reached: 0, failed: 0, totalMs: 0 })));
      let reached = 5 * site.rate * (peak ? 2 : 1);
      groups.get(key).forEach((sum, step) => {
        let delay = 0;
        let failed = 0;
        if (peak) {
          const index = windowIndex - 2;
          const delayedStep = siteIndex === 2 ? 0 : 1;
          if (step === delayedStep) delay = peakDelays[siteIndex][index];
          if (siteIndex === 1 && step === 1) failed = [0, 2, 1, 0][index];
          if (siteIndex === 2 && step === 2) failed = [1, 2, 2, 1][index];
        }
        sum.reached += reached;
        sum.failed += failed;
        sum.totalMs += reached * (site.base[step] + delay);
        reached -= failed;
      });
    });
    return groups;
  }

  function cell(row, value, heading = false) {
    const element = document.createElement(heading ? 'th' : 'td');
    if (heading) element.scope = 'row';
    element.textContent = value;
    row.append(element);
    return element;
  }

  function render() {
    const byCountry = panel.querySelector('input[type=radio]:checked').value === 'country';
    const peak = frame >= 2;
    const phase = peak ? t('Peak', 'Pic') : t('Baseline', 'Référence');
    const windowLabel = (frame * 5) + '–' + ((frame + 1) * 5) + ' s';
    panel.querySelector('#window-label').textContent = windowLabel;
    panel.querySelector('[data-location]').textContent = byCountry ? t('Country', 'Pays') : 'Site';
    slider.value = frame;
    slider.setAttribute('aria-valuetext', phase + ', ' + windowLabel);
    for (const button of phaseButtons) button.setAttribute('aria-pressed', Number(button.dataset.window) === (peak ? 2 : 0));
    play.textContent = timer !== null ? t('Pause', 'Pause') : frame === 5 ? t('Replay', 'Rejouer') : t('Play', 'Lire');
    const groups = collect(frame, byCountry);
    const baseline = collect(0, byCountry);
    const rows = document.createDocumentFragment();
    for (const [location, samples] of groups) {
      const metrics = samples.map((s, i) => {
        const mean = s.totalMs / s.reached;
        const ref = baseline.get(location)[i];
        return { ...s, mean, change: mean - ref.totalMs / ref.reached };
      });
      const score = m => peak ? m.change : m.mean;
      const top = metrics.reduce((best, m, i) => score(m) > score(metrics[best]) ? i : best, 0);
      metrics.forEach((m, i) => {
        if (i !== top && !m.failed) return;
        const row = document.createElement('tr');
        cell(row, location, true);
        const step = cell(row, labels[steps[i]]);
        const status = document.createElement('span');
        status.className = 'step-status ' + (m.failed ? 'failed' : peak ? 'slower' : '');
        status.textContent = m.failed ? t('Failing', 'En échec') : peak ? t('Slower', 'Ralentissement') : t('Slowest', 'Plus lente');
        step.append(status);
        const latency = cell(row, number.format(m.mean) + ' ms');
        latency.dataset.label = t('Mean latency', 'Latence moyenne');
        if (peak && m.change > 0) {
          const delta = document.createElement('small');
          delta.textContent = '+' + number.format(m.change) + ' ms';
          latency.append(delta);
        }
        cell(row, m.failed + ' / ' + m.reached).dataset.label = t('Failures / reached', 'Échecs / atteintes');
        rows.append(row);
      });
    }
    tbody.replaceChildren(rows);
  }

  function stop() {
    clearInterval(timer);
    timer = null;
  }

  function select(index, announce = false) {
    frame = index;
    render();
    if (announce) panel.querySelector('[data-announcement]').textContent = slider.getAttribute('aria-valuetext');
  }

  play.addEventListener('click', () => {
    if (timer !== null) { stop(); render(); return; }
    if (frame === 5) frame = 0;
    timer = setInterval(() => {
      if (frame === 4) stop();
      select(frame + 1, frame === 1 || frame === 4);
    }, 2500);
    render();
  });
  for (const button of phaseButtons) button.addEventListener('click', () => {
    stop();
    select(Number(button.dataset.window), true);
  });
  slider.addEventListener('input', () => { stop(); select(Number(slider.value)); });
  for (const radio of panel.querySelectorAll('input[type=radio]')) radio.addEventListener('change', render);
  document.addEventListener('visibilitychange', () => { if (document.hidden) { stop(); render(); } });
  render();
  panel.hidden = false;
})();
