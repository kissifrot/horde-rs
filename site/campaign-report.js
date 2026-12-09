// Report contents stay in this closure. Render all file-derived labels as text.
(() => {
  const panel = document.querySelector('#campaign-report');
  if (!panel) return;
  const fr = document.documentElement.lang === 'fr';
  const t = (en, french) => fr ? french : en;
  const get = selector => panel.querySelector(selector);
  const input = get('[data-before]');
  const afterInput = get('[data-after]');
  const regressions = get('[data-regressions]');
  const thresholds = get('.report-thresholds');
  const p95Input = get('[data-p95-threshold]');
  const failureInput = get('[data-failure-threshold]');
  const phase = get('[data-phase]');
  const level = get('[data-level]');
  const step = get('[data-step]');
  const clear = get('[data-clear]');
  const status = get('[role=status]');
  const pageSize = 50;
  const number = new Intl.NumberFormat(fr ? 'fr' : 'en', { maximumFractionDigits: 2 });
  let report = null;
  let after = null;
  let phasePairs = [];
  let afterGeneration = 0;
  let page = 0;
  let generation = 0;

  const measurement = value => Number.isFinite(value) ? number.format(value) : '—';
  const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
  function validate(data) {
    if (!object(data) || data.type !== 'campaign' || data.schema_version !== 1 ||
        typeof data.partial !== 'boolean' || !Array.isArray(data.phases)) {
      throw new Error(t('Choose a version 1 Horde campaign report.', 'Choisissez un rapport de campagne Horde de version 1.'));
    }
    const invalid = () => { throw new Error(t('Invalid phase or measurement in the report.', 'Palier ou mesure invalide dans le rapport.')); };
    if (data.budget_unit !== undefined && !['requests', 'iterations'].includes(data.budget_unit)) invalid();
    const unique = (rows, key) => new Set(rows.map(key)).size === rows.length;
    for (const p of data.phases) {
      if (!object(p) || typeof p.name !== 'string' || !Array.isArray(p.regions)) invalid();
      for (const key of ['regions', 'sites', 'countries']) {
        if (p[key] === undefined) continue;
        if (!Array.isArray(p[key])) invalid();
        for (const row of p[key]) {
          if (!object(row) || typeof row.country !== 'string' ||
              (row.site != null && typeof row.site !== 'string') ||
              (key === 'regions' && typeof row.grunt !== 'string') ||
              (row.metrics != null && !object(row.metrics))) invalid();
          if (row.steps !== undefined && (!Array.isArray(row.steps) ||
              row.steps.some(s => !object(s) || typeof s.name !== 'string') || !unique(row.steps, s => s.name))) invalid();
        }
        if (!unique(p[key], r => locationKey(r, key))) invalid();
      }
    }
    if (!unique(data.phases, p => p.name)) invalid();
    return data;
  }

  function option(value, label) { return new Option(label, value); }

  // Map keys are derived from report identities, never from their array position.
  function pairs(left, right, key) {
    const joined = new Map();
    for (const before of left || []) joined.set(key(before), { before });
    for (const after of right || []) {
      const id = key(after);
      const pair = joined.get(id) || {};
      pair.after = after;
      joined.set(id, pair);
    }
    return [...joined.values()];
  }

  function locationKey(row, grouping) {
    if (grouping === 'countries') return row.country;
    return JSON.stringify([row.country, row.site ?? null, grouping === 'regions' ? row.grunt : null]);
  }

  function selectedPairs() {
    return phase.value === 'all' ? phasePairs : [phasePairs[Number(phase.value)]];
  }

  function updateSteps() {
    const selected = step.value;
    const names = new Set();
    for (const p of selectedPhases()) {
      for (const row of p[level.value] || []) {
        for (const s of row.steps || []) names.add(s.name);
      }
    }
    step.replaceChildren(option('summary', t('Summary', 'Synthèse')));
    if (names.size) {
      step.add(option('steps', t('All steps', 'Toutes les étapes')));
      for (const name of names) step.add(option('step:' + name, name));
    }
    if ([...step.options].some(o => o.value === selected)) step.value = selected;
  }

  function selectedPhases() {
    return selectedPairs().flatMap(pair => [pair.before, pair.after].filter(Boolean));
  }

  function place(row) {
    if (level.value === 'countries') return row.country;
    const site = row.site ?? t('(unspecified site)', '(site non renseigné)');
    return level.value === 'regions' ? [row.country, row.site, row.grunt].filter(Boolean).join(' / ') : row.country + ' / ' + site;
  }

  function coverage(row) {
    if (!row) return '—';
    if (level.value === 'regions') return typeof row.status === 'string' ? row.status : '—';
    return measurement(row.reporting_grunts) + '/' + measurement(row.grunts);
  }

  function complete(row) {
    if (!row) return false;
    if (level.value === 'regions') return row.status === 'complete';
    return row.partial !== true && row.grunts > 0 && row.reporting_grunts === row.grunts;
  }

  function delta(before, current, comparable) {
    return comparable && Number.isFinite(before) && Number.isFinite(current) ? current - before : null;
  }

  function reachesThreshold(change, minimum, before, current) {
    if (!(change > 0)) return false;
    // Allow for rounding in the subtraction of two reported decimal values.
    const tolerance = Number.EPSILON * Math.max(Math.abs(before), Math.abs(current), minimum);
    return change >= minimum || minimum - change <= tolerance;
  }

  function comparison(before, current, change, unit) {
    const values = measurement(before) + ' → ' + measurement(current);
    if (change === null) return values;
    const sign = change > 0 ? '+' : change < 0 ? '−' : '';
    const size = change !== 0 && Math.abs(change) < 0.01 ? '<' + measurement(0.01) : measurement(Math.abs(change));
    return values + ' (' + sign + size + ' ' + unit + ')';
  }

  function compareRows(summary, rateUnit, visibleRow, addRow) {
    const minP95 = p95Input.valueAsNumber;
    const minFailure = failureInput.valueAsNumber;
    for (const { before: p, after: q } of selectedPairs()) {
      const phaseName = (p || q).name;
      for (const { before: a, after: b } of pairs(p?.[level.value], q?.[level.value], r => locationKey(r, level.value))) {
        const measures = summary ? [{ before: a, after: b }] : pairs(a?.steps, b?.steps, s => s.name);
        for (const { before: x, after: y } of measures) {
          const name = (x || y).name;
          if (!summary && step.value !== 'steps' && step.value !== 'step:' + name) continue;
          const ok = complete(a) && complete(b);
          const mean = delta(x?.mean_ms, y?.mean_ms, ok);
          const p95 = delta(x?.p95_ms, y?.p95_ms, ok);
          const failure = delta(x?.failure_rate_percent, y?.failure_rate_percent, ok);
          const slower = reachesThreshold(p95, minP95, x?.p95_ms, y?.p95_ms);
          const moreFailures = reachesThreshold(failure, minFailure, x?.failure_rate_percent, y?.failure_rate_percent);
          const worse = slower || moreFailures;
          if (regressions.checked && !worse) continue;
          if (!visibleRow()) continue;
          const findings = [];
          if (!x || !y) findings.push(x ? t('Before only', 'Avant seul') : t('After only', 'Après seul'));
          else if (!ok) findings.push(t('Incomplete coverage', 'Couverture incomplète'));
          else if (p95 === null && mean === null && failure === null) findings.push(t('No paired measurements', 'Mesures non comparables'));
          else {
            if (slower) findings.push(t('Higher p95', 'p95 en hausse'));
            if (moreFailures) findings.push(t('More failures', 'Taux d’échec en hausse'));
          }
          const prefix = [phaseName, place(a || b)];
          if (!summary) prefix.push(name);
          const metric = r => summary && level.value === 'regions' ? r?.metrics : r;
          const counts = r => r && Number.isFinite(metric(r)?.completed)
            ? measurement(metric(r).failed) + '/' + measurement(metric(r).completed) : '—';
          const speed = r => r?.iterations_per_second ?? r?.requests_per_second;
          addRow([...prefix, findings.join(' · ') || '—', coverage(a) + ' → ' + coverage(b),
            counts(x) + ' → ' + counts(y), comparison(x?.failure_rate_percent, y?.failure_rate_percent, failure, 'pt'),
            comparison(x?.p95_ms, y?.p95_ms, p95, 'ms'), summary
              ? comparison(speed(x), speed(y), delta(speed(x), speed(y), ok), rateUnit)
              : comparison(x?.mean_ms, y?.mean_ms, mean, 'ms')], worse);
        }
      }
    }
  }

  function render() {
    const invalidThreshold = after && (!p95Input.validity.valid || !failureInput.validity.valid);
    get('[data-threshold-error]').hidden = !invalidThreshold;
    if (invalidThreshold) {
      get('.report-scroll').hidden = true;
      get('.report-pages').hidden = true;
      get('[data-empty]').hidden = true;
      return;
    }
    const rateUnit = journeys(report) ? t('journeys/s', 'parcours/s') : 'req/s';
    const summary = step.value === 'summary';
    const labels = [t('Phase', 'Palier'), level.selectedOptions[0].textContent, t('Reporting', 'Couverture')];
    if (summary) {
      labels.push(t('Target', 'Cible') + ' (' + rateUnit + ')', t('Achieved', 'Atteint') + ' (' + rateUnit + ')', t('Completed', 'Terminés'));
    } else {
      labels.push(t('Step', 'Étape'), t('Reached', 'Atteintes'), t('Skipped', 'Sautées'), t('Mean (ms)', 'Moy. (ms)'));
    }
    labels.push(t('Failed', 'Échecs'), t('Failure %', 'Échecs %'), 'p95 (ms)');
    get('caption').textContent = summary ? t('Campaign summary', 'Synthèse de campagne') : t('Journey steps', 'Étapes du parcours');
    if (after) {
      labels.splice(2);
      if (!summary) labels.push(t('Step', 'Étape'));
      labels.push(t('Finding', 'Constat'), t('Reporting', 'Couverture'), t('Failed / reached', 'Échecs / atteintes'),
        t('Failure rate (%)', 'Taux d’échec (%)'), 'p95 (ms)', summary ? rateUnit : t('Mean (ms)', 'Moy. (ms)'));
      get('caption').textContent = t('Before → After (change)', 'Avant → Après (écart)');
    }
    const head = document.createElement('tr');
    for (const label of labels) {
      const th = document.createElement('th');
      th.scope = 'col';
      th.textContent = label;
      head.append(th);
    }
    get('thead').replaceChildren(head);
    const body = document.createDocumentFragment();
    let count = 0;
    const visibleRow = () => Math.floor(count++ / pageSize) === page;
    function addRow(values, worse = false) {
      const tr = document.createElement('tr');
      if (worse) tr.className = 'has-regression';
      for (const value of values) {
        const td = document.createElement('td');
        td.textContent = value;
        tr.append(td);
      }
      body.append(tr);
    }
    if (after) compareRows(summary, rateUnit, visibleRow, addRow);
    else for (const p of selectedPhases()) {
      for (const row of p[level.value] || []) {
        const grunt = level.value === 'regions';
        const prefix = [p.name, place(row), coverage(row)];
        if (summary) {
          if (!visibleRow()) continue;
          const metrics = grunt ? row.metrics : row;
          addRow([...prefix, ...[row.target_iterations_per_second ?? row.target_rps,
            row.iterations_per_second ?? row.requests_per_second, metrics?.completed, metrics?.failed,
            row.failure_rate_percent, row.p95_ms].map(measurement)]);
        } else {
          for (const s of row.steps || []) {
            if (step.value === 'steps' || step.value === 'step:' + s.name) {
              if (!visibleRow()) continue;
              addRow([...prefix, s.name, ...[s.completed, s.skipped, s.mean_ms, s.failed, s.failure_rate_percent, s.p95_ms].map(measurement)]);
            }
          }
        }
      }
    }
    get('tbody').replaceChildren(body);
    get('.report-scroll').hidden = !count;
    get('[data-empty]').hidden = count > 0;
    get('[data-empty]').textContent = after && regressions.checked ? t('No increase reaches either threshold for this selection.', 'Aucune hausse n’atteint les seuils pour cette sélection.') : t('No measurements for this selection.', 'Aucune mesure pour cette sélection.');
    get('.report-pages').hidden = count <= pageSize;
    get('[data-page]').textContent = (page + 1) + ' / ' + Math.ceil(count / pageSize);
    get('[data-prev]').disabled = page === 0;
    get('[data-next]').disabled = (page + 1) * pageSize >= count;
  }

  function refresh() {
    const previousLevel = level.value;
    page = 0;
    phasePairs = pairs(report?.phases, after?.phases, p => p.name);
    phase.replaceChildren();
    step.replaceChildren();
    get('tbody').replaceChildren();
    regressions.checked = false;
    thresholds.hidden = !after;
    get('[data-threshold-error]').hidden = true;
    regressions.parentElement.hidden = !after;
    get('[data-comparison-note]').hidden = !after;
    get('[data-results]').hidden = !phasePairs.length;
    clear.hidden = !report;
    afterInput.disabled = !report;
    get('[data-remove-after]').hidden = !after;
    const describe = (file, data) => [file.name, data.partial ? t('Partial campaign', 'Campagne partielle') :
      t('Complete campaign', 'Campagne complète'), data.scenario].filter(v => typeof v === 'string').join(' · ');
    status.textContent = report ? describe(input.files[0], report) : '';
    if (after) status.textContent += ' → ' + describe(afterInput.files[0], after);
    if (!phasePairs.length) {
      if (report) status.textContent += t(' · No phases recorded.', ' · Aucun palier enregistré.');
      return;
    }
    phase.add(option('all', t('All phases', 'Tous les paliers')));
    phasePairs.forEach(({before, after: current}, i) => {
      const p = before || current;
      phase.add(option(String(i), p.name + (!after && Number.isFinite(p.seconds) ? ' · ' + number.format(p.seconds) + ' s' : '')));
    });
    for (const o of level.options) o.disabled = !selectedPhases().some(p => p[o.value]?.length);
    level.value = [...level.options].find(o => !o.disabled && o.value === previousLevel)?.value ||
      [...level.options].find(o => !o.disabled)?.value || 'regions';
    updateSteps();
    if (after && [...step.options].some(o => o.value === 'steps')) step.value = 'steps';
    render();
  }

  function reset(keepInput = false) {
    generation++;
    afterGeneration++;
    report = after = null;
    for (const field of [p95Input, failureInput]) field.value = field.defaultValue;
    if (!keepInput) input.value = '';
    afterInput.value = '';
    level.value = 'sites';
    refresh();
  }

  function journeys(data) {
    return data.budget_unit === 'iterations' || typeof data.scenario === 'string';
  }

  for (const field of [input, afterInput]) field.addEventListener('change', async () => {
    const file = field.files[0];
    if (!file) return;
    const second = field === afterInput;
    if (!second) reset(true);
    const active = second ? ++afterGeneration : ++generation;
    if (second) { after = null; refresh(); }
    status.textContent = t('Reading the file…', 'Lecture du fichier…');
    try {
      const source = await file.text();
      if (active !== (second ? afterGeneration : generation)) return;
      const parsed = validate(JSON.parse(source));
      if (second) {
        if (journeys(parsed) !== journeys(report)) {
          throw new Error(t('Choose two reports with the same workload unit (requests or journeys).', 'Choisissez deux rapports avec la même unité de charge (requêtes ou parcours).'));
        }
        after = parsed;
      } else report = parsed;
      refresh();
    } catch (error) {
      if (active !== (second ? afterGeneration : generation)) return;
      field.value = '';
      if (second) after = null; else report = null;
      refresh();
      const message = error instanceof SyntaxError ? t('Invalid JSON. Check the file and try again.', 'JSON invalide. Vérifiez le fichier puis réessayez.')
        : error instanceof Error ? error.message : t('Could not read the file.', 'Lecture du fichier impossible.');
      status.textContent += (status.textContent ? ' · ' : '') + message;
    }
  });
  get('[data-remove-after]').addEventListener('click', () => {
    afterGeneration++;
    after = null;
    afterInput.value = '';
    refresh();
    afterInput.focus();
  });
  function updateRegressionFilter() {
    page = 0;
    render();
  }
  regressions.addEventListener('change', updateRegressionFilter);
  for (const field of [p95Input, failureInput]) field.addEventListener('input', updateRegressionFilter);
  for (const select of [phase, level, step]) select.addEventListener('change', () => {
    page = 0;
    if (select !== step) updateSteps();
    render();
  });
  get('[data-prev]').addEventListener('click', () => { page--; render(); });
  get('[data-next]').addEventListener('click', () => { page++; render(); });
  clear.addEventListener('click', () => { reset(); input.focus(); });
  window.addEventListener('pagehide', () => reset());
  panel.hidden = false;
  document.querySelector('[data-open-report]').hidden = false;
})();
