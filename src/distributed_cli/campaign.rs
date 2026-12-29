mod live_steps;
use super::*;
use futures_util::future::join_all;
use horde_rs::distributed::transport::RequestCounts;
use horde_rs::distributed::{
    DistributedHistogram,
    controller::{PreparedScenario, ScenarioControllerReport, ScenarioMeasurement},
    transport::{campaign_profile_name, valid_profile_name},
};
use serde_json::json;
use std::collections::BTreeSet;
use tokio::sync::watch;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    url: String,
    allowed_ips: Vec<IpAddr>,
}

impl Target {
    pub(super) async fn install(
        self,
        controllers: &[PathBuf],
        user_agent: Option<&str>,
    ) -> Result<Profile, BoxError> {
        let url = reqwest::Url::parse(&self.url)?;
        let networks = self
            .allowed_ips
            .into_iter()
            .map(|ip| ip.to_canonical().into())
            .collect();
        let mut profile = fixed_profile(url, user_agent, networks)?;
        if profile.plan.url.scheme() == "https"
            || !profile
                .plan
                .url
                .host_str()
                .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
                .is_some_and(|ip| ip.to_canonical().is_loopback())
        {
            let [controller] = controllers else {
                return Err(
                    "a remote campaign target requires exactly one controller certificate".into(),
                );
            };
            profile.policy = profile
                .policy
                .authorize_campaign(&profile.plan.url, certificate(controller)?.as_ref())
                .await?;
        }
        Ok(profile)
    }
}

#[derive(Args)]
pub(crate) struct CampaignArgs {
    /// Controller configuration with TLS identity and Grunt inventory.
    #[arg(long)]
    config: PathBuf,
    /// JSON campaign with a target URL or named scenario, Grunt allocations and ordered phases.
    #[arg(long)]
    plan: PathBuf,
    /// Output format: live progress and phase tables in text, or a final JSON report.
    #[arg(long, value_enum, default_value = "json")]
    format: ReportFormat,
    /// Controller deadline per phase after preflight, including draining journeys.
    #[arg(long, default_value_t = 65, value_parser = clap::value_parser!(u64).range(1..=3600))]
    deadline: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Campaign {
    url: Option<String>,
    scenario: Option<String>,
    regions: Vec<Region>,
    phases: Vec<Phase>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    country: String,
    site: Option<String>,
    grunt: SocketAddr,
    percent: u8,
    concurrency: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Phase {
    name: String,
    rate: u64,
    seconds: u64,
}

#[derive(Clone, Copy)]
enum Unit {
    Requests,
    Iterations,
}

impl Unit {
    fn name(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            Self::Iterations => "iterations",
        }
    }
    fn budget_key(self) -> &'static str {
        match self {
            Self::Requests => "request_budget",
            Self::Iterations => "iteration_budget",
        }
    }
    fn target_key(self) -> &'static str {
        match self {
            Self::Requests => "target_rps",
            Self::Iterations => "target_iterations_per_second",
        }
    }
    fn rate_key(self) -> &'static str {
        match self {
            Self::Requests => "requests_per_second",
            Self::Iterations => "iterations_per_second",
        }
    }
    fn rate_label(self) -> &'static str {
        match self {
            Self::Requests => "Req/s",
            Self::Iterations => "Iter/s",
        }
    }
}

impl Campaign {
    fn unit(&self) -> Unit {
        if self.scenario.is_some() {
            Unit::Iterations
        } else {
            Unit::Requests
        }
    }

    fn profile(&self) -> Result<String, BoxError> {
        let url = match (&self.url, &self.scenario) {
            (None, Some(name)) if valid_profile_name(name) => return Ok(name.clone()),
            (None, Some(_)) => return Err("invalid installed scenario name".into()),
            (Some(url), None) => reqwest::Url::parse(url)?,
            _ => return Err("supply exactly one of url or scenario".into()),
        };
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
            return Err("campaign target must be an HTTP(S) URL".into());
        }
        Ok(campaign_profile_name(&url))
    }

    fn assign<'a>(&self, grunts: &'a [Grunt]) -> Result<Vec<&'a Grunt>, BoxError> {
        self.regions
            .iter()
            .map(|region| {
                grunts
                    .iter()
                    .find(|g| g.address == region.grunt)
                    .ok_or_else(|| {
                        format!(
                            "country {}: Grunt {} missing from inventory",
                            region.country, region.grunt
                        )
                    })
            })
            .collect::<Result<_, _>>()
            .map_err(Into::into)
    }

    #[cfg(feature = "mcp")]
    pub(super) fn preview(&self, grunts: &[Grunt]) -> Result<serde_json::Value, BoxError> {
        self.profile()?;
        let budgets = self.budgets()?;
        let assigned = self.assign(grunts)?;
        let unit = self.unit();
        let mut phases = Vec::with_capacity(self.phases.len());
        for (phase, shares) in self.phases.iter().zip(budgets) {
            let mut assignments = Vec::with_capacity(shares.len());
            for ((region, grunt), share) in self.regions.iter().zip(&assigned).zip(shares) {
                assignments.push(json!({
                    "country": region.country, "site": region.site, "grunt": grunt.address,
                    "percent": region.percent, (unit.target_key()): share.rate_per_second,
                    (unit.budget_key()): share.requests, "concurrency": share.concurrency,
                }));
            }
            phases.push(json!({
                "name": phase.name, "seconds": phase.seconds, "rate": phase.rate,
                "budget_unit": unit.name(), "assignments": assignments,
            }));
        }
        Ok(json!(phases))
    }

    fn budgets(&self) -> Result<Vec<Vec<Budget>>, BoxError> {
        if self.regions.is_empty()
            || self.regions.len() > 32
            || self.phases.is_empty()
            || self.phases.len() > MAX_RUN_RECORDS
        {
            return Err("campaign requires 1–32 regions and 1–64 phases".into());
        }
        let mut peers = BTreeSet::new();
        for r in &self.regions {
            if r.country.len() != 2 || !r.country.bytes().all(|c| c.is_ascii_uppercase()) {
                return Err(
                    format!("Grunt {} needs a two-letter uppercase country", r.grunt).into(),
                );
            }
            if r.site.as_ref().is_some_and(|site| site.trim().is_empty()) {
                return Err(format!("Grunt {} has an empty site label", r.grunt).into());
            }
            if !peers.insert(r.grunt) {
                return Err(format!("duplicate Grunt address {}", r.grunt).into());
            }
            if r.percent == 0 {
                return Err(format!("Grunt {} needs a positive allocation", r.grunt).into());
            }
        }
        if self
            .regions
            .iter()
            .map(|r| u64::from(r.percent))
            .sum::<u64>()
            != 100
        {
            return Err("regional percentages must sum to 100".into());
        }
        let mut names = BTreeSet::new();
        self.phases
            .iter()
            .map(|phase| {
                if phase.name.trim().is_empty()
                    || !names.insert(&phase.name)
                    || phase.rate == 0
                    || phase.rate > MAX_RATE * self.regions.len() as u64
                {
                    return Err("invalid or duplicate phase name or invalid phase rate".into());
                }
                // Largest remainders preserve the total rate. Ties follow plan order.
                let weighted: Vec<_> = self
                    .regions
                    .iter()
                    .map(|r| phase.rate * u64::from(r.percent))
                    .collect();
                let mut rates: Vec<_> = weighted.iter().map(|w| w / 100).collect();
                let mut order: Vec<_> = (0..rates.len()).collect();
                order.sort_by_key(|&i| std::cmp::Reverse(weighted[i] % 100));
                let remaining = phase.rate - rates.iter().sum::<u64>();
                for i in order.into_iter().take(remaining as usize) {
                    rates[i] += 1;
                }
                self.regions
                    .iter()
                    .zip(rates)
                    .map(|(r, rate)| {
                        let budget = Budget {
                            requests: Some(
                                rate.checked_mul(phase.seconds)
                                    .ok_or("phase budget overflow")?,
                            ),
                            concurrency: r.concurrency,
                            rate_per_second: rate,
                            duration: Some(Duration::from_secs(phase.seconds)),
                        };
                        DEFAULT_PROFILE_LIMITS.validate(budget).map_err(|e| {
                            format!(
                                "phase {}, Grunt {} ({}): {e}",
                                phase.name, r.grunt, r.country
                            )
                        })?;
                        Ok(budget)
                    })
                    .collect()
            })
            .collect()
    }
}

type JourneySteps = [(String, ScenarioMeasurement)];

/// All contributing profiles passed the same ordered step and revision check.
/// Merge one step at a time so reporting does not retain extra group histograms.
fn step_rows(members: &[&JourneySteps], journeys: u64) -> Result<Vec<serde_json::Value>, BoxError> {
    let Some(first) = members.first() else {
        return Ok(Vec::new());
    };
    let mut rows = Vec::with_capacity(first.len());
    for (index, (name, _)) in first.iter().enumerate() {
        let mut completed = 0;
        let mut failed = 0;
        let mut latency: Option<std::borrow::Cow<'_, DistributedHistogram>> = None;
        for member in members {
            let step = &member[index].1;
            completed += step.completed;
            failed += step.failed;
            if let Some(histogram) = step.histogram.as_ref().filter(|h| h.count() > 0) {
                match &mut latency {
                    None => latency = Some(std::borrow::Cow::Borrowed(histogram)),
                    Some(merged) => merged.to_mut().merge(histogram)?,
                }
            }
        }
        rows.push(json!({
            "name": name, "completed": completed, "failed": failed, "skipped": journeys - completed,
            "failure_rate_percent": (completed > 0).then_some(100.0 * failed as f64 / completed as f64),
            "mean_ms": latency.as_ref().and_then(|h| h.mean_ms()),
            "p95_ms": latency.and_then(|h| h.percentile(95)).map(|d| d.as_secs_f64() * 1000.0),
        }));
    }
    Ok(rows)
}

#[derive(Default)]
struct GroupSummary<'a> {
    steps: Vec<&'a JourneySteps>,
    assigned: usize,
    reporting: usize,
    target_rps: u64,
    completed: u64,
    failed: u64,
    longest_run: Duration,
    histogram: Option<DistributedHistogram>,
}

impl<'a> GroupSummary<'a> {
    fn record(&mut self, sample: &'a Sample) -> Result<(), BoxError> {
        if let Some(histogram) = &sample.histogram {
            if let Some(merged) = &mut self.histogram {
                merged.merge(histogram)?;
            } else {
                self.histogram = Some(histogram.clone());
            }
        }
        if !sample.steps.is_empty() {
            self.steps.push(&sample.steps);
        }
        self.reporting += 1;
        self.completed += sample.counts.completed;
        self.failed += sample.counts.failed;
        self.longest_run = self.longest_run.max(sample.elapsed);
        Ok(())
    }

    fn row(self, phase_seconds: u64, unit: Unit) -> Result<serde_json::Value, BoxError> {
        let window = self.longest_run.max(Duration::from_secs(phase_seconds));
        let mut row = json!({
            "grunts": self.assigned,
            "reporting_grunts": self.reporting,
            "partial": self.reporting < self.assigned,
            (unit.target_key()): self.target_rps,
            "completed": self.completed,
            "failed": self.failed,
            (unit.rate_key()): (self.reporting > 0).then_some(self.completed as f64 / window.as_secs_f64()),
            "failure_rate_percent": (self.completed > 0).then_some(100.0 * self.failed as f64 / self.completed as f64),
            "p95_ms": self.histogram.and_then(|h| h.percentile(95)).map(|d| d.as_secs_f64() * 1000.0),
        });
        if matches!(unit, Unit::Iterations) {
            row["steps"] = json!(step_rows(&self.steps, self.completed)?);
        }
        Ok(row)
    }
}

#[derive(serde::Serialize)]
struct PhaseReport<'a> {
    name: &'a str,
    rate: u64,
    seconds: u64,
    regions: Vec<serde_json::Value>,
    sites: Vec<serde_json::Value>,
    countries: Vec<serde_json::Value>,
}

fn terminal_label(label: &str) -> String {
    label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn print_text_status(
    has_failures: bool,
    partial: bool,
    interruption: Option<&str>,
) -> std::io::Result<()> {
    let (status, tone) = if partial {
        ("PARTIAL", Tone::Warning)
    } else if has_failures {
        ("COMPLETE WITH ERRORS", Tone::Warning)
    } else {
        ("COMPLETE", Tone::Good)
    };
    let mut output = TextReport::new("Campaign", status, tone);
    if let Some(reason) = interruption {
        output.field("Interruption:", reason);
    }
    output.print()
}

fn print_phase(phase: &PhaseReport<'_>, unit: Unit) -> std::io::Result<()> {
    let mut output = TextReport::empty();
    output.section(&format!(
        "Phase {} ({} s, target {} {})",
        terminal_label(phase.name),
        phase.seconds,
        phase.rate,
        unit.rate_label()
    ));
    let site_width = phase
        .sites
        .iter()
        .map(|row| {
            row["site"]
                .as_str()
                .unwrap_or("(unspecified)")
                .chars()
                .count()
        })
        .max()
        .unwrap_or(0)
        .max(4);
    output.line(format_args!(
        "{:<7} {:<7} {:<site_width$} {:>8} {:>8} {:>8} {:>9} {:>9}",
        "Group",
        "Country",
        "Site",
        "Grunts",
        "Target/s",
        unit.rate_label(),
        "Failed %",
        "p95 ms"
    ));
    for (level, rows) in [("Country", &phase.countries), ("Site", &phase.sites)] {
        for row in rows {
            let site = if level == "Site" {
                terminal_label(row["site"].as_str().unwrap_or("(unspecified)"))
            } else {
                String::new()
            };
            let coverage = format!("{}/{}", row["reporting_grunts"], row["grunts"]);
            let metric = |key: &str| {
                row[key]
                    .as_f64()
                    .map_or_else(|| "n/a".to_string(), |v| format!("{v:.2}"))
            };
            output.line(format_args!(
                "{level:<7} {:<7} {site:<site_width$} {coverage:>8} {:>8} {:>8} {:>9} {:>9}",
                row["country"].as_str().expect("country label"),
                row[unit.target_key()].to_string(),
                metric(unit.rate_key()),
                metric("failure_rate_percent"),
                metric("p95_ms")
            ));
        }
    }
    if matches!(unit, Unit::Iterations) {
        for (level, groups) in [("Country", &phase.countries), ("Site", &phase.sites)] {
            for group in groups {
                let steps = group["steps"].as_array().expect("scenario step rows");
                if steps.is_empty() {
                    continue;
                }
                let country = group["country"].as_str().expect("country label");
                let location = match group.get("site") {
                    Some(site) => format!(
                        "{country} / {}",
                        terminal_label(site.as_str().unwrap_or("(unspecified)"))
                    ),
                    None => country.to_owned(),
                };
                output.section(&format!("Steps | {level} {location}"));
                output.line(format_args!(
                    "{:>7} {:>7} {:>7} {:>9} {:>9}  Step",
                    "Reached", "Failed", "Skipped", "Failed %", "p95 ms"
                ));
                for step in steps {
                    let metric = |key: &str| {
                        step[key]
                            .as_f64()
                            .map_or_else(|| "n/a".into(), |v| format!("{v:.2}"))
                    };
                    output.line(format_args!(
                        "{:>7} {:>7} {:>7} {:>9} {:>9}  {}",
                        step["completed"].to_string(),
                        step["failed"].to_string(),
                        step["skipped"].to_string(),
                        metric("failure_rate_percent"),
                        metric("p95_ms"),
                        terminal_label(step["name"].as_str().expect("step name"))
                    ));
                }
            }
        }
    }
    output.print()
}

#[derive(Default)]
struct LiveGroup {
    assigned: usize,
    reporting: usize,
    counts: RequestCounts,
}

fn print_progress(
    phase: &Phase,
    unit: Unit,
    regions: &[Region],
    counters: &[watch::Sender<Option<RequestCounts>>],
    previous: &mut [Option<RequestCounts>],
    window: Duration,
    remaining: Duration,
) -> std::io::Result<()> {
    let mut sites = BTreeMap::<_, LiveGroup>::new();
    let mut countries = BTreeMap::<_, LiveGroup>::new();
    for ((region, counter), last) in regions.iter().zip(counters).zip(previous) {
        let current = *counter.borrow();
        let delta = last.zip(current).and_then(|(old, new)| {
            Some(RequestCounts {
                completed: new.completed.checked_sub(old.completed)?,
                failed: new.failed.checked_sub(old.failed)?,
            })
        });
        *last = current;
        let site = sites
            .entry((&region.country, region.site.as_deref()))
            .or_default();
        let country = countries.entry(&region.country).or_default();
        for group in [site, country] {
            group.assigned += 1;
            if let Some(delta) = delta {
                group.reporting += 1;
                group.counts.completed += delta.completed;
                group.counts.failed += delta.failed;
            }
        }
    }

    let mut output = TextReport::empty();
    let remaining = remaining.as_secs_f64().ceil() as u64;
    output.section(&format!(
        "Live {} | {remaining}s remaining",
        terminal_label(&phase.name)
    ));
    output.line(format_args!(
        "{:<7} {:<7} {:<18} {:>8} {:>9} {:>9}",
        "Group",
        "Country",
        "Site",
        "Grunts",
        unit.rate_label(),
        "Failed %"
    ));
    let rows = countries
        .into_iter()
        .map(|(country, group)| ("Country", country, "", group))
        .chain(sites.into_iter().map(|((country, site), group)| {
            ("Site", country, site.unwrap_or("(unspecified)"), group)
        }));
    for (level, country, site, group) in rows {
        let counts = group.counts;
        let coverage = format!("{}/{}", group.reporting, group.assigned);
        let rate = if group.reporting > 0 {
            format!("{:.2}", counts.completed as f64 / window.as_secs_f64())
        } else {
            "n/a".into()
        };
        let failure = if counts.completed > 0 {
            format!(
                "{:.2}",
                100.0 * counts.failed as f64 / counts.completed as f64
            )
        } else {
            "n/a".into()
        };
        output.line(format_args!(
            "{level:<7} {country:<7} {:<18} {coverage:>8} {rate:>9} {failure:>9}",
            terminal_label(site)
        ));
    }
    output.write_to(std::io::stderr().lock())
}

struct Sample {
    steps: Vec<(String, ScenarioMeasurement)>,
    counts: RequestCounts,
    metrics: serde_json::Value,
    elapsed: Duration,
    histogram: Option<DistributedHistogram>,
}

struct MemberResult {
    status: Option<AgentStatus>,
    partial: bool,
    reason: Option<serde_json::Value>,
    sample: Option<Sample>,
}

impl MemberResult {
    fn requests(report: ControllerReport, grunt: &Grunt) -> Self {
        let address = grunt.address.to_string();
        let aggregate = report.aggregate;
        Self {
            status: aggregate.agents().get(&address).copied().flatten(),
            partial: report.interrupted || aggregate.is_partial(),
            reason: report.capacity_failures.get(&address).map(|r| json!(r)),
            sample: aggregate.agent_elapsed(&address).map(|elapsed| {
                let metrics = aggregate.metrics();
                Sample {
                    steps: Vec::new(),
                    counts: RequestCounts {
                        completed: metrics.completed,
                        failed: metrics.failed,
                    },
                    metrics: json!(metrics),
                    elapsed,
                    histogram: aggregate.histogram().cloned(),
                }
            }),
        }
    }

    fn iterations(report: ScenarioControllerReport) -> Self {
        let agent = &report.agents[0];
        let counts = RequestCounts {
            completed: report.totals.completed,
            failed: report.totals.failed,
        };
        Self {
            status: agent.status,
            partial: report.is_partial(),
            reason: agent.rejection.map(|r| json!(r)),
            sample: (agent.status == Some(AgentStatus::Complete)).then(|| Sample {
                steps: report.steps,
                counts,
                metrics: json!(counts),
                elapsed: report.elapsed,
                histogram: report.totals.histogram,
            }),
        }
    }
}

pub(super) async fn run(
    args: CampaignArgs,
    cancel: Cancellation,
    mut signals: tokio::sync::watch::Receiver<Option<crate::signals::Interrupt>>,
) -> Result<ExitCode, BoxError> {
    let plan: Campaign = read_json(&args.plan, "campaign")?;
    let profile = plan.profile()?;
    let unit = plan.unit();
    let mut revision = None;
    let mut baseline = live_steps::Baseline::default();
    let budgets = plan.budgets()?;
    let config = ControllerConfig::read(&args.config)?;
    let specs = inventory::Inventory::read(&config.inventory_path(&args.config))?.specs()?;
    let default = config.server_name.map(ServerName::try_from).transpose()?;
    let controller = build_controller(&config.tls, config.private_network)?;
    let grunts = resolve_grunts(specs, default.as_ref(), config.private_network);
    controller.validate_grunts(&grunts)?;
    let assigned = plan.assign(&grunts)?;
    let mut phases = Vec::new();
    let mut partial = false;
    let mut has_failures = false;
    for (phase, shares) in plan.phases.iter().zip(budgets) {
        if signals.borrow().is_some() {
            break;
        }
        let live = matches!(args.format, ReportFormat::Text);
        let mut prepared: Vec<Option<PreparedScenario<'_>>> = Vec::with_capacity(shares.len());
        let mut setup_error = None;
        if plan.scenario.is_some() {
            let checks = join_all(assigned.iter().zip(&shares).map(|(&grunt, &budget)| {
                controller.prepare_scenario_share(grunt, &profile, budget, &cancel)
            }))
            .await;
            for (grunt, check) in assigned.iter().zip(checks) {
                match check {
                    Ok(check) => {
                        let description = check.description();
                        if revision.get_or_insert_with(|| description.clone()) != description {
                            setup_error = Some(format!(
                                "Grunt {} has a different scenario revision or steps",
                                grunt.address
                            ));
                            break;
                        }
                        prepared.push(Some(check));
                    }
                    Err(error) => {
                        setup_error = Some(format!("Grunt {}: {error}", grunt.address));
                        break;
                    }
                }
            }
        }
        if live && let Some(error) = &setup_error {
            eprintln!("Scenario preflight failed: {error}");
        }
        prepared.resize_with(shares.len(), || None);
        let phase_end = tokio::time::Instant::now() + Duration::from_secs(phase.seconds);
        let deadline = Duration::from_secs(args.deadline);
        let counters: Vec<_> = shares.iter().map(|_| watch::channel(None).0).collect();
        let step_names = revision
            .as_ref()
            .map(|r| r.steps.as_slice())
            .unwrap_or_default();
        let step_updates: Vec<_> = shares
            .iter()
            .map(|_| watch::channel(Vec::new()).0)
            .collect();
        let jobs = join_all(
            assigned
                .iter()
                .zip(&shares)
                .zip(counters.iter().zip(&step_updates))
                .zip(prepared)
                .map(|(((&grunt, &budget), (counter, steps)), prepared)| {
                    let cancel = cancel.clone();
                    let error = setup_error.as_ref();
                    let controller = &controller;
                    let profile = &profile;
                    async move {
                        if let Some(error) = error {
                            return Err::<_, BoxError>(error.clone().into());
                        }
                        if let Some(prepared) = prepared {
                            let report = prepared
                                .run_with_step_progress(
                                    controller,
                                    deadline,
                                    cancel,
                                    live.then_some(counter),
                                    live.then_some(steps),
                                )
                                .await;
                            return Ok(MemberResult::iterations(report));
                        }
                        let report = if live {
                            controller
                                .run_with_progress(
                                    grunt, profile, budget, deadline, cancel, counter,
                                )
                                .await?
                        } else {
                            controller
                                .run(
                                    std::slice::from_ref(grunt),
                                    profile,
                                    budget,
                                    deadline,
                                    cancel,
                                )
                                .await?
                        };
                        Ok(MemberResult::requests(report, grunt))
                    }
                }),
        );
        tokio::pin!(jobs);
        let reports = if live {
            let mut step_tracker = live_steps::Tracker::new(&plan.regions, step_names.len());
            let mut previous = vec![Some(RequestCounts::default()); shares.len()];
            let mut last = tokio::time::Instant::now();
            let period = Duration::from_secs(1);
            let mut ticks = tokio::time::interval_at(last + period, period);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    reports = &mut jobs => break reports,
                    _ = ticks.tick() => {
                        let now = tokio::time::Instant::now();
                        let _ = print_progress(phase, unit, &plan.regions, &counters, &mut previous,
                            now - last, phase_end.saturating_duration_since(now));
                        if !step_names.is_empty() {
                            let _ = step_tracker.render(step_names, &step_updates, &baseline).write_to(std::io::stderr().lock());
                        }
                        last = now;
                    }
                }
            }
        } else {
            jobs.await
        };
        let mut sites = BTreeMap::<_, GroupSummary>::new();
        let mut countries = BTreeMap::<_, GroupSummary>::new();
        let mut rows = Vec::new();
        for ((region, share), report) in plan.regions.iter().zip(&shares).zip(&reports) {
            let site = sites.entry((&region.country, &region.site)).or_default();
            let country = countries.entry(&region.country).or_default();
            for group in [&mut *site, &mut *country] {
                group.assigned += 1;
                group.target_rps += share.rate_per_second;
            }
            let mut row = json!({"country": region.country, "grunt": region.grunt, "percent": region.percent, (unit.target_key()): share.rate_per_second, (unit.budget_key()): share.requests});
            if let Some(site) = &region.site {
                row["site"] = json!(site);
            }
            match report {
                Ok(report) => {
                    partial |= report.partial;
                    row["status"] = json!(agent_status(report.status).0);
                    if let Some(reason) = &report.reason {
                        row["reason"] = reason.clone();
                    }
                    if let Some(sample) = &report.sample {
                        site.record(sample)?;
                        country.record(sample)?;
                        if !sample.steps.is_empty() {
                            row["steps"] =
                                json!(step_rows(&[&sample.steps], sample.counts.completed)?);
                        }
                        let counts = sample.counts;
                        has_failures |= counts.failed > 0;
                        row["metrics"] = sample.metrics.clone();
                        row["failure_rate_percent"] = json!(
                            (counts.completed > 0)
                                .then_some(100.0 * counts.failed as f64 / counts.completed as f64)
                        );
                        row["elapsed_seconds"] = json!(sample.elapsed.as_secs_f64());
                        row[unit.rate_key()] = json!(
                            counts.completed as f64
                                / sample
                                    .elapsed
                                    .max(Duration::from_secs(phase.seconds))
                                    .as_secs_f64()
                        );
                        row["p95_ms"] = json!(
                            sample
                                .histogram
                                .as_ref()
                                .and_then(|h| h.percentile(95))
                                .map(|d| d.as_secs_f64() * 1000.0)
                        );
                    }
                }
                Err(error) => {
                    row["status"] = json!("error");
                    row["error"] = json!(error.to_string());
                    partial = true;
                }
            }
            rows.push(row);
        }
        let sites: Vec<_> = sites
            .into_iter()
            .map(|((country, site), group)| {
                let mut row = group.row(phase.seconds, unit)?;
                row["country"] = json!(country);
                row["site"] = json!(site);
                Ok(row)
            })
            .collect::<Result<_, BoxError>>()?;
        let countries: Vec<_> = countries
            .into_iter()
            .map(|(country, group)| {
                let mut row = group.row(phase.seconds, unit)?;
                row["country"] = json!(country);
                Ok(row)
            })
            .collect::<Result<_, BoxError>>()?;
        let report = PhaseReport {
            name: &phase.name,
            rate: phase.rate,
            seconds: phase.seconds,
            regions: rows,
            sites,
            countries,
        };
        match args.format {
            ReportFormat::Text => {
                print_phase(&report, unit)?;
                if phase.name == plan.phases[0].name && !partial && plan.scenario.is_some() {
                    baseline = live_steps::Baseline::from_phase(&report);
                }
            }
            ReportFormat::Json => phases.push(report),
        }
        if partial || signals.borrow().is_some() {
            break;
        }
        tokio::select! {
            _ = tokio::time::sleep_until(phase_end) => {},
            _ = signals.changed() => break,
        }
    }
    let signal = *signals.borrow();
    partial |= signal.is_some();
    let interruption = signal.map(|s| s.label());
    match args.format {
        ReportFormat::Text => print_text_status(has_failures, partial, interruption)?,
        ReportFormat::Json => println!(
            "{}",
            json!({"schema_version":1,"type":"campaign","budget_unit":unit.name(),"scenario":plan.scenario,"partial":partial,"interruption":interruption,"phases":phases})
        ),
    }
    Ok(ExitCode::from(
        signal.map_or(u8::from(partial), |s| s.code()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_failure_rate_uses_only_journeys_reaching_the_step() {
        let measure = |completed, failed| ScenarioMeasurement {
            completed,
            failed,
            histogram: None,
        };
        let a = vec![
            ("open".into(), measure(9, 1)),
            ("pay".into(), measure(8, 2)),
        ];
        let b = vec![
            ("open".into(), measure(3, 1)),
            ("pay".into(), measure(2, 1)),
        ];
        let steps = step_rows(&[&a, &b], 12).unwrap();
        assert_eq!(steps[1]["completed"], 10);
        assert_eq!(steps[1]["skipped"], 2);
        assert_eq!(steps[1]["failed"], 3);
        assert_eq!(steps[1]["failure_rate_percent"], 30.0);
    }

    #[test]
    fn regional_rates_preserve_totals_and_reject_unrepresentable_phases() {
        let mut plan: Campaign = serde_json::from_value(json!({
            "url": "http://127.0.0.1/",
            "regions": [
                {"country":"FR","grunt":"127.0.0.1:8081","percent":50,"concurrency":1},
                {"country":"CA","grunt":"127.0.0.1:8082","percent":50,"concurrency":1}
            ],
            "phases": [{"name":"baseline","rate":5,"seconds":1}]
        }))
        .unwrap();
        let shares = plan.budgets().unwrap();
        assert_eq!(shares[0][0].rate_per_second, 3);
        assert_eq!(shares[0][1].rate_per_second, 2);
        plan.regions[1].country = "FR".to_string();
        plan.regions[0].site = Some("Paris".to_string());
        plan.regions[1].site = Some("Paris".to_string());
        assert_eq!(plan.budgets().unwrap(), shares);
        let second_grunt = plan.regions[1].grunt;
        plan.regions[1].grunt = plan.regions[0].grunt;
        assert!(plan.budgets().is_err());
        plan.regions[1].grunt = second_grunt;
        plan.phases[0].rate = 1;
        assert!(plan.budgets().is_err());
        plan.phases[0].rate = 2000;
        plan.phases[0].seconds = 11;
        assert!(plan.budgets().is_err());
        plan.phases[0].seconds = 1;
        plan.regions[1].percent = 49;
        assert!(plan.budgets().is_err());
    }
}
