// Report contents stay in this closure. Render all file-derived labels as text.
(() => {
  const panel = document.querySelector('#campaign-report');
  if (!panel) return;
  const fr = document.documentElement.lang === 'fr';
  const t = (en, french) => fr ? french : en;
  const get = selector => panel.querySelector(selector);
  const input = get('input[type=file]');
  const phase = get('[data-phase]');
  const level = get('[data-level]');
  const step = get('[data-step]');
  const clear = get('[data-clear]');
  const status = get('[role=status]');
  const pageSize = 50;
  const number = new Intl.NumberFormat(fr ? 'fr' : 'en', { maximumFractionDigits: 2 });
  let report = null;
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
              row.steps.some(s => !object(s) || typeof s.name !== 'string'))) invalid();
        }
      }
    }
    return data;
  }

  function option(value, label) { return new Option(label, value); }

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
    return phase.value === 'all' ? report.phases : [report.phases[Number(phase.value)]];
  }

  function place(row) {
    if (level.value === 'countries') return row.country;
    const site = row.site ?? t('(unspecified site)', '(site non renseigné)');
    return level.value === 'regions' ? [row.country, row.site, row.grunt].filter(Boolean).join(' / ') : row.country + ' / ' + site;
  }

  function render() {
    const journeys = report.budget_unit === 'iterations' || typeof report.scenario === 'string';
    const rateUnit = journeys ? t('journeys/s', 'parcours/s') : 'req/s';
    const summary = step.value === 'summary';
    const labels = [t('Phase', 'Palier'), level.selectedOptions[0].textContent, t('Reporting', 'Couverture')];
    if (summary) {
      labels.push(t('Target', 'Cible') + ' (' + rateUnit + ')', t('Achieved', 'Atteint') + ' (' + rateUnit + ')', t('Completed', 'Terminés'));
    } else {
      labels.push(t('Step', 'Étape'), t('Reached', 'Atteintes'), t('Skipped', 'Sautées'), t('Mean (ms)', 'Moy. (ms)'));
    }
    labels.push(t('Failed', 'Échecs'), t('Failure %', 'Échecs %'), 'p95 (ms)');
    get('caption').textContent = summary ? t('Campaign summary', 'Synthèse de campagne') : t('Journey steps', 'Étapes du parcours');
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
    function addRow(values) {
      const tr = document.createElement('tr');
      for (const value of values) {
        const td = document.createElement('td');
        td.textContent = value;
        tr.append(td);
      }
      body.append(tr);
    }
    for (const p of selectedPhases()) {
      for (const row of p[level.value] || []) {
        const grunt = level.value === 'regions';
        const coverage = grunt ? (typeof row.status === 'string' ? row.status : '—') : measurement(row.reporting_grunts) + '/' + measurement(row.grunts);
        const prefix = [p.name, place(row), coverage];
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
    get('[data-empty]').textContent = t('No measurements for this selection.', 'Aucune mesure pour cette sélection.');
    get('.report-pages').hidden = count <= pageSize;
    get('[data-page]').textContent = (page + 1) + ' / ' + Math.ceil(count / pageSize);
    get('[data-prev]').disabled = page === 0;
    get('[data-next]').disabled = (page + 1) * pageSize >= count;
  }

  function reset() {
    report = null;
    page = 0;
    phase.replaceChildren();
    step.replaceChildren();
    get('tbody').replaceChildren();
    get('[data-results]').hidden = true;
    clear.hidden = true;
    status.textContent = '';
  }
  input.addEventListener('change', async () => {
    const file = input.files[0];
    if (!file) return;
    const active = ++generation;
    reset();
    status.textContent = t('Reading the file…', 'Lecture du fichier…');
    try {
      const source = await file.text();
      if (active !== generation) return;
      report = validate(JSON.parse(source));
      clear.hidden = false;
      const state = report.partial ? t('Partial campaign', 'Campagne partielle') : t('Complete campaign', 'Campagne complète');
      status.textContent = [file.name, state, report.scenario].filter(v => typeof v === 'string').join(' · ');
      if (!report.phases.length) {
        status.textContent += t(' · No phases recorded.', ' · Aucun palier enregistré.');
        return;
      }
      phase.add(option('all', t('All phases', 'Tous les paliers')));
      report.phases.forEach((p, i) => phase.add(option(String(i), p.name + (Number.isFinite(p.seconds) ? ' · ' + number.format(p.seconds) + ' s' : ''))));
      for (const o of level.options) o.disabled = !report.phases.some(p => p[o.value]?.length);
      level.value = [...level.options].find(o => !o.disabled)?.value || 'regions';
      updateSteps();
      render();
      get('[data-results]').hidden = false;
    } catch (error) {
      if (active !== generation) return;
      reset();
      input.value = '';
      status.textContent = error instanceof SyntaxError ? t('Invalid JSON. Check the file and try again.', 'JSON invalide. Vérifiez le fichier puis réessayez.')
        : error instanceof Error ? error.message : t('Could not read the file.', 'Lecture du fichier impossible.');
    }
  });
  for (const select of [phase, level, step]) select.addEventListener('change', () => {
    page = 0;
    if (select !== step) updateSteps();
    render();
  });
  get('[data-prev]').addEventListener('click', () => { page--; render(); });
  get('[data-next]').addEventListener('click', () => { page++; render(); });
  clear.addEventListener('click', () => { generation++; reset(); input.value = ''; input.focus(); });
  window.addEventListener('pagehide', () => { generation++; reset(); input.value = ''; });
  panel.hidden = false;
  document.querySelector('[data-open-report]').hidden = false;
})();
