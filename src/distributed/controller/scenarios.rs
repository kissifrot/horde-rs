use super::{
    BoxError, Controller, Grunt, IO_TIMEOUT, MAX_RESULT_METADATA, Operation, Outcome,
    PREFLIGHT_CONCURRENCY, Reply, RunStatus, exchange, plan_budgets, read_frame_limited,
};
pub use crate::distributed::scenarios::ScenarioMeasurement;
use crate::distributed::{
    AgentStatus, Budget, Cancellation,
    scenarios::{Observation, SCENARIO_LIMITS, ScenarioAggregate, ScenarioPayload, valid_lengths},
    transport::{ErrorCode, ScenarioDescription, valid_profile_name},
};
use futures_util::{StreamExt, future::join_all, stream};
use std::{net::SocketAddr, time::Duration};
use tokio::net::TcpStream;
use tokio::{
    io::AsyncReadExt,
    time::{Instant, timeout, timeout_at},
};
use tokio_rustls::client::TlsStream;

pub struct ScenarioControllerReport {
    pub totals: ScenarioMeasurement,
    pub steps: Vec<(String, ScenarioMeasurement)>,
    pub agents: Vec<ScenarioAgent>,
    pub elapsed: Duration,
    pub interrupted: bool,
}

pub struct ScenarioAgent {
    pub address: SocketAddr,
    pub status: Option<AgentStatus>,
    pub rejection: Option<ErrorCode>,
}

pub struct ScenarioPreflight {
    pub epoch: [u8; 16],
    pub description: ScenarioDescription,
}

impl ScenarioControllerReport {
    pub fn is_partial(&self) -> bool {
        self.interrupted
            || self
                .agents
                .iter()
                .any(|agent| agent.status != Some(AgentStatus::Complete))
    }
}

impl Controller {
    /// Read the installed scenario from every peer in inventory order, without a workload budget.
    pub async fn preflight_scenario(
        &self,
        grunts: &[Grunt],
        profile: &str,
        cancel: Cancellation,
    ) -> Result<Vec<Result<ScenarioPreflight, BoxError>>, BoxError> {
        if !valid_profile_name(profile) {
            return Err("invalid scenario profile name".into());
        }
        self.validate_grunts(grunts)?;
        let mut run_id = [0; 16];
        getrandom::fill(&mut run_id).map_err(|_| "could not generate scenario check identifier")?;
        Ok(stream::iter(0..grunts.len())
            .map(|index| {
                let cancel = &cancel;
                async move {
                    self.describe(&grunts[index], run_id, profile, None, cancel)
                        .await
                }
            })
            .buffered(PREFLIGHT_CONCURRENCY)
            .collect()
            .await)
    }

    /// Check the installed revision on every assigned peer before submitting any load.
    pub async fn run_scenario(
        &self,
        grunts: &[Grunt],
        profile: &str,
        budget: Budget,
        deadline: Duration,
        cancel: Cancellation,
    ) -> Result<ScenarioControllerReport, BoxError> {
        if !valid_profile_name(profile) || budget.requests.is_none() || budget.duration.is_some() {
            return Err("invalid scenario profile or iteration budget".into());
        }
        self.validate_grunts(grunts)?;
        let shares = plan_budgets(budget, grunts.len(), deadline)?;
        for share in &shares {
            SCENARIO_LIMITS.validate(*share)?;
        }
        let mut run_id = [0; 16];
        getrandom::fill(&mut run_id).map_err(|_| "could not generate run identifier")?;
        let start = Instant::now();
        let by = start + deadline;
        let active = &grunts[..shares.len()];
        let mut epochs = Vec::with_capacity(active.len());
        let mut description: Option<ScenarioDescription> = None;
        let results = join_all(active.iter().zip(&shares).map(|(grunt, share)| {
            timeout_at(
                by,
                self.describe(grunt, run_id, profile, Some(*share), &cancel),
            )
        }))
        .await;
        for (grunt, result) in active.iter().zip(results) {
            let found = result
                .map_err(|_| {
                    format!(
                        "Grunt {}: scenario preflight deadline exceeded",
                        grunt.address
                    )
                })?
                .map_err(|error| format!("Grunt {}: {error}", grunt.address))?;
            if description
                .as_ref()
                .is_some_and(|expected| expected != &found.description)
            {
                return Err(format!(
                    "Grunt {}: scenario {profile:?} has a different revision or step list",
                    grunt.address
                )
                .into());
            }
            epochs.push(found.epoch);
            description.get_or_insert(found.description);
        }
        let description = description.expect("nonempty budget shares");
        let mut aggregate = ScenarioAggregate::new(description.steps.len());
        let outcomes = join_all(active.iter().zip(&shares).zip(epochs).map(
            |((grunt, share), epoch)| {
                let prepared = PreparedScenario {
                    grunt,
                    profile,
                    budget: *share,
                    run_id,
                    epoch,
                    description: description.clone(),
                };
                prepared.submit(self, by, cancel.clone(), None, None)
            },
        ))
        .await;
        let agents = active
            .iter()
            .zip(shares)
            .zip(outcomes)
            .map(|((grunt, share), outcome)| {
                record_agent(&mut aggregate, grunt.address, share, outcome)
            })
            .collect();
        Ok(ScenarioControllerReport {
            totals: aggregate.totals,
            steps: description.steps.into_iter().zip(aggregate.steps).collect(),
            agents,
            elapsed: start.elapsed(),
            interrupted: cancel.is_cancelled(),
        })
    }

    /// Bind an installed revision, epoch and weighted budget before any phase starts.
    pub async fn prepare_scenario_share<'a>(
        &self,
        grunt: &'a Grunt,
        profile: &'a str,
        budget: Budget,
        cancel: &Cancellation,
    ) -> Result<PreparedScenario<'a>, BoxError> {
        self.validate_grunts(std::slice::from_ref(grunt))?;
        if !valid_profile_name(profile) || budget.requests.is_none() {
            return Err("invalid scenario profile or iteration budget".into());
        }
        SCENARIO_LIMITS.validate(budget)?;
        let mut run_id = [0; 16];
        getrandom::fill(&mut run_id).map_err(|_| "could not generate run identifier")?;
        let found = self
            .describe(grunt, run_id, profile, Some(budget), cancel)
            .await?;
        Ok(PreparedScenario {
            grunt,
            profile,
            budget,
            run_id,
            epoch: found.epoch,
            description: found.description,
        })
    }

    async fn describe(
        &self,
        grunt: &Grunt,
        run_id: [u8; 16],
        profile: &str,
        budget: Option<Budget>,
        cancel: &Cancellation,
    ) -> Result<ScenarioPreflight, BoxError> {
        let mut signal = cancel.subscribe();
        tokio::select! {
            biased;
            _ = crate::wait_for_cancel(&mut signal) => Err("scenario preflight interrupted".into()),
            result = async {
                let (epoch, mut stream) = timeout(IO_TIMEOUT, self.connect(grunt, false)).await??;
                let reply = exchange(&mut stream, epoch, run_id, Operation::DescribeScenario {
                    profile: profile.to_owned(),
                    budget,
                }).await?;
                match reply {
                    Reply::ScenarioProfile { description } if description.valid() => Ok(ScenarioPreflight { epoch, description }),
                    Reply::Error { code: ErrorCode::NodeUnavailable } => Err("Node.js 20+ unavailable on Grunt".into()),
                    Reply::Error { code: ErrorCode::PlaywrightUnavailable } => Err("Playwright (playwright-core) unavailable on Grunt".into()),
                    Reply::Error { code: ErrorCode::ChromiumUnavailable } => Err("Chromium missing or unable to launch on Grunt".into()),
                    Reply::Error { code: ErrorCode::UnknownProfile } => Err(format!("scenario {profile:?} is not installed").into()),
                    Reply::Error { code: ErrorCode::Rejected } => Err("scenario iteration budget exceeds local limits".into()),
                    _ => Err("invalid scenario profile description".into()),
                }
            } => result,
        }
    }
}

fn record_agent(
    aggregate: &mut ScenarioAggregate,
    address: SocketAddr,
    budget: Budget,
    outcome: Option<Outcome>,
) -> ScenarioAgent {
    let mut rejection = None;
    let status = match outcome {
        Some(Outcome::Scenario(payload)) => match aggregate.merge(payload, budget) {
            Ok(()) => Some(AgentStatus::Complete),
            Err(_) => Some(AgentStatus::Invalid),
        },
        Some(Outcome::State(status)) => Some(match status {
            RunStatus::Cancelled => AgentStatus::Cancelled,
            RunStatus::AgentDeadline => AgentStatus::AgentDeadline,
            RunStatus::SampleLimit => AgentStatus::SampleLimit,
            _ => AgentStatus::Failed,
        }),
        Some(Outcome::Rejected(code)) => {
            rejection = Some(code);
            Some(AgentStatus::Failed)
        }
        Some(Outcome::Result(..)) => Some(AgentStatus::Invalid),
        None => None,
    };
    ScenarioAgent {
        address,
        status,
        rejection,
    }
}

pub struct PreparedScenario<'a> {
    grunt: &'a Grunt,
    profile: &'a str,
    budget: Budget,
    run_id: [u8; 16],
    epoch: [u8; 16],
    description: ScenarioDescription,
}

impl PreparedScenario<'_> {
    pub fn description(&self) -> &ScenarioDescription {
        &self.description
    }

    async fn submit(
        self,
        controller: &Controller,
        by: Instant,
        cancel: Cancellation,
        progress: Option<&tokio::sync::watch::Sender<Option<super::RequestCounts>>>,
        step_updates: Option<&tokio::sync::watch::Sender<Vec<crate::StepCounts>>>,
    ) -> Option<Outcome> {
        let submission = Operation::SubmitScenario {
            profile: self.profile.to_owned(),
            revision: self.description.revision,
            budget: self.budget,
        };
        let expected = Some((
            self.description.steps.len(),
            self.budget.requests.expect("validated iteration budget"),
        ));
        timeout_at(by, async {
            let connection = controller
                .connect_for_submission(self.grunt, &cancel, progress.is_some())
                .await?;
            if connection.0 != self.epoch {
                return Ok(Outcome::Rejected(ErrorCode::StaleEpoch));
            }
            Controller::drive_connected(
                connection,
                self.run_id,
                submission,
                expected,
                cancel,
                progress,
                step_updates,
            )
            .await
        })
        .await
        .ok()
        .and_then(|r| {
            r.inspect_err(|e| eprintln!("Grunt {}: {e}", self.grunt.address))
                .ok()
        })
    }

    /// Submit exactly the preflighted share. Measure one complete journey per sample.
    pub async fn run(
        self,
        controller: &Controller,
        deadline: Duration,
        cancel: Cancellation,
        progress: Option<&tokio::sync::watch::Sender<Option<super::RequestCounts>>>,
    ) -> ScenarioControllerReport {
        self.run_with_step_progress(controller, deadline, cancel, progress, None)
            .await
    }

    pub async fn run_with_step_progress(
        self,
        controller: &Controller,
        deadline: Duration,
        cancel: Cancellation,
        progress: Option<&tokio::sync::watch::Sender<Option<super::RequestCounts>>>,
        step_updates: Option<&tokio::sync::watch::Sender<Vec<crate::StepCounts>>>,
    ) -> ScenarioControllerReport {
        let address = self.grunt.address;
        let budget = self.budget;
        let steps = self.description.steps.clone();
        let start = Instant::now();
        let outcome = self
            .submit(
                controller,
                start + deadline,
                cancel.clone(),
                progress,
                step_updates,
            )
            .await;
        let mut aggregate = ScenarioAggregate::new(steps.len());
        let agent = record_agent(&mut aggregate, address, budget, outcome);
        if let Some(tx) = progress {
            tx.send_replace((agent.status == Some(AgentStatus::Complete)).then_some(
                super::RequestCounts {
                    completed: aggregate.totals.completed,
                    failed: aggregate.totals.failed,
                },
            ));
        }
        if let Some(tx) = step_updates {
            if agent.status != Some(AgentStatus::Complete) {
                tx.send_replace(Vec::new());
            } else if !tx.borrow().is_empty() {
                let final_steps = aggregate
                    .steps
                    .iter()
                    .map(|s| crate::StepCounts {
                        completed: s.completed,
                        failed: s.failed,
                        total_us: (s
                            .histogram
                            .as_ref()
                            .and_then(|h| h.mean_ms())
                            .unwrap_or_default()
                            * 1000.0
                            * s.completed as f64)
                            .round() as u64,
                    })
                    .collect();
                tx.send_replace(final_steps);
            }
        }
        ScenarioControllerReport {
            totals: aggregate.totals,
            steps: steps.into_iter().zip(aggregate.steps).collect(),
            agents: vec![agent],
            elapsed: start.elapsed(),
            interrupted: cancel.is_cancelled(),
        }
    }
}

pub(super) async fn collect(
    stream: &mut TlsStream<TcpStream>,
    reply: Reply,
    steps: usize,
    iterations: u64,
) -> Result<Outcome, BoxError> {
    let Reply::ScenarioResult { histogram_bytes } = reply else {
        return Err("missing completed Grunt scenario result".into());
    };
    if !valid_lengths(&histogram_bytes, steps, iterations) {
        return Err("invalid Grunt scenario result lengths".into());
    }
    let metadata = read_frame_limited::<Vec<Observation>>(stream, MAX_RESULT_METADATA)
        .await?
        .ok_or("missing Grunt scenario result metadata")?;
    let mut histograms = Vec::with_capacity(histogram_bytes.len());
    for bytes in histogram_bytes {
        let mut histogram = vec![0; bytes];
        stream.read_exact(&mut histogram).await?;
        histograms.push(histogram);
    }
    Ok(Outcome::Scenario(ScenarioPayload {
        metadata,
        histograms,
    }))
}
