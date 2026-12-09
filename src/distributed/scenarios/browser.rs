use super::{
    BoxError, Budget, Duration, Engine, ErrorCode, MAX_SCENARIO_BYTES, Observation, RunStatus,
    SCENARIO_LIMITS, ScenarioDescription, ScenarioPayload, ScenarioProfile, encode_histogram,
};
use crate::BoundedLatency;
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::{Instant, MissedTickBehavior},
};

pub(super) const MAX_BROWSER_STEPS: usize = 64;

// Keep this probe parseable by old Node versions so an outdated runtime
// can report its own diagnostic before requiring modern Playwright code.
const PROBE: &str = r#"
if (parseInt(process.versions.node, 10) < 20) process.exit(20);
var chromium;
try { chromium = require('playwright-core').chromium; }
catch (_) { process.exit(21); }
if (!chromium || typeof chromium.launch !== 'function') process.exit(21);
chromium.launch({ executablePath: process.env.HORDE_CHROMIUM_PATH })
    .then(function (browser) { return browser.close(); })
    .catch(function () { process.exitCode = 22; });
"#;

fn node(script: &str) -> Command {
    let mut command = Command::new("node");
    command
        .args(["-e", script])
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

impl ScenarioProfile {
    /// Launch and close Chromium without loading a scenario or contacting its targets.
    pub(in crate::distributed) async fn probe_browser() -> Result<(), ErrorCode> {
        let mut child = node(PROBE)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|_| ErrorCode::NodeUnavailable)?;
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .map_err(|_| ErrorCode::ChromiumUnavailable)?
            .map_err(|_| ErrorCode::NodeUnavailable)?;
        match status.code() {
            Some(0) => Ok(()),
            Some(20) => Err(ErrorCode::NodeUnavailable),
            Some(21) => Err(ErrorCode::PlaywrightUnavailable),
            Some(22) => Err(ErrorCode::ChromiumUnavailable),
            _ => Err(ErrorCode::NodeUnavailable),
        }
    }

    pub fn from_browser_json(input: &[u8], user_agent: Option<String>) -> Result<Self, BoxError> {
        Self::from_browser_json_with_deadline(input, user_agent, None)
    }

    pub fn from_browser_json_with_deadline(
        input: &[u8],
        user_agent: Option<String>,
        deadline: Option<Duration>,
    ) -> Result<Self, BoxError> {
        let max_duration = deadline.unwrap_or(SCENARIO_LIMITS.max_duration);
        if max_duration.is_zero() || Instant::now().checked_add(max_duration).is_none() {
            return Err("invalid browser run deadline".into());
        }
        if input.len() > MAX_SCENARIO_BYTES {
            return Err("distributed browser scenario exceeds 1 MiB".into());
        }
        let mut document = crate::browser::prepare(input, |name| std::env::var(name).ok())?;
        crate::browser::set_user_agent(&mut document, user_agent.as_deref())?;
        let steps = document["steps"].as_array().expect("validated steps");
        if steps.len() > MAX_BROWSER_STEPS {
            return Err("distributed browser scenarios allow up to 64 steps".into());
        }
        let description = ScenarioDescription {
            revision: ring::digest::digest(&ring::digest::SHA256, input)
                .as_ref()
                .try_into()
                .unwrap(),
            steps: steps
                .iter()
                .enumerate()
                .map(|(i, step)| format!("{} {}", i + 1, step["action"].as_str().unwrap()))
                .collect(),
        };
        Ok(Self {
            description,
            engine: Engine::Browser(document),
            limits: super::AgentLimits {
                max_duration,
                ..SCENARIO_LIMITS
            },
            timeout: Duration::from_secs(10),
            user_agent,
        })
    }
}

#[derive(Deserialize)]
struct Iteration {
    durations: Vec<u64>,
    failed: bool,
}

async fn iteration(
    input: std::sync::Arc<str>,
    live: Option<&crate::progress::StepProgress>,
    step_count: usize,
) -> Result<(Iteration, Duration), RunStatus> {
    let start = Instant::now();
    let mut command = node(include_str!("../../browser.cjs"));
    command.args(["--", "measure"]);
    if live.is_some() {
        command.arg("live-steps");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| RunStatus::Failed)?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .await
        .map_err(|_| RunStatus::Failed)?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut observed = 0;
    let mut report: Option<Iteration> = None;
    while let Some(line) = lines.next_line().await.map_err(|_| RunStatus::Failed)? {
        if report.is_some() {
            return Err(RunStatus::Failed);
        }
        if let Some(live) = live
            && line.starts_with('[')
        {
            let (index, micros, failed): (usize, u64, bool) =
                serde_json::from_str(&line).map_err(|_| RunStatus::Failed)?;
            if index != observed || index >= step_count {
                return Err(RunStatus::Failed);
            }
            live.record(index, Duration::from_micros(micros), failed);
            observed += 1;
        } else {
            report = Some(serde_json::from_str(&line).map_err(|_| RunStatus::Failed)?);
        }
    }
    let report = report.ok_or(RunStatus::Failed)?;
    if !child.wait().await.map_err(|_| RunStatus::Failed)?.success()
        || live.is_some() && observed != report.durations.len()
    {
        return Err(RunStatus::Failed);
    }
    Ok((report, start.elapsed()))
}

#[derive(Default)]
struct Measurement {
    failed: u64,
    latency: Option<BoundedLatency>,
}

impl Measurement {
    fn record(&mut self, duration: Duration, failed: bool) -> Result<(), RunStatus> {
        self.failed += u64::from(failed);
        self.latency
            .get_or_insert_with(BoundedLatency::new_growing)
            .record(duration)
            .map_err(|_| RunStatus::Failed)
    }
}

pub(super) async fn run(
    mut document: Value,
    budget: Budget,
    steps: usize,
    timeout: Duration,
    progress: Option<&crate::RunProgress>,
) -> Result<ScenarioPayload, RunStatus> {
    document["timeoutMs"] = (timeout.as_millis() as u64).into();
    let mut inputs = crate::browser::BrowserInputs::new(document);
    let iterations = budget.requests.expect("validated browser budget");
    let start = Instant::now();
    let end = budget.duration.map(|duration| start + duration);
    // Browser completions are collected serially by the buffered stream.
    let live = progress
        .map(|p| p.start(start.into_std(), 1))
        .transpose()
        .map_err(|_| RunStatus::Failed)?;
    let mut clock = tokio::time::interval(Duration::from_nanos(
        1_000_000_000u64.div_ceil(budget.rate_per_second),
    ));
    clock.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let work = stream::unfold((0, clock), |(i, mut clock)| async move {
        if i == iterations {
            return None;
        }
        if let Some(end) = end {
            if tokio::time::timeout_at(end, clock.tick()).await.is_err() || Instant::now() >= end {
                return None;
            }
        } else {
            clock.tick().await;
        }
        Some(((), (i + 1, clock)))
    })
    .map(|()| {
        iteration(
            inputs.next_input(),
            progress.and_then(|p| p.steps.as_deref()),
            steps,
        )
    })
    .buffer_unordered(budget.concurrency as usize);
    tokio::pin!(work);
    let mut measures = (0..=steps)
        .map(|_| Measurement::default())
        .collect::<Vec<_>>();
    while let Some(outcome) = work.next().await {
        let (report, elapsed) = outcome?;
        let n = report.durations.len();
        if n == 0 || n > steps || (!report.failed && n != steps) {
            return Err(RunStatus::Failed);
        }
        measures[0].record(elapsed, report.failed)?;
        if let Some(live) = &live {
            let total = &measures[0];
            live[0].record(
                total.latency.as_ref().unwrap().len() as usize,
                total.failed as usize,
                report.failed,
            );
        }
        for (i, micros) in report.durations.into_iter().enumerate() {
            measures[i + 1].record(Duration::from_micros(micros), report.failed && i + 1 == n)?;
        }
    }
    let mut payload = ScenarioPayload {
        metadata: Vec::new(),
        histograms: Vec::new(),
    };
    for m in measures {
        let completed = m.latency.as_ref().map_or(0, |h| h.len());
        // The wire codec requires the fixed distributed histogram bounds.
        let mut fixed = BoundedLatency::new();
        if let Some(h) = m.latency {
            fixed.merge(&h).map_err(|_| RunStatus::Failed)?;
        }
        payload.metadata.push(Observation {
            completed,
            failed: m.failed,
        });
        payload
            .histograms
            .push(encode_histogram(Some(&fixed), completed).map_err(|_| RunStatus::Failed)?);
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_deadline_defaults_to_sixty_seconds_and_accepts_local_override() {
        let input = br#"{"version":1,"steps":[{"action":"goto","url":"http://127.0.0.1/"}]}"#;
        let default = ScenarioProfile::from_browser_json(input, None).unwrap();
        assert_eq!(default.limits.max_duration, Duration::from_secs(60));

        let deadline = Duration::from_secs(120);
        let profile =
            ScenarioProfile::from_browser_json_with_deadline(input, None, Some(deadline)).unwrap();
        assert_eq!(profile.limits.max_duration, deadline);
        assert!(
            ScenarioProfile::from_browser_json_with_deadline(input, None, Some(Duration::ZERO))
                .is_err()
        );
    }
}
