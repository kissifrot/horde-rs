use super::{PhaseReport, Region, TextReport, terminal_label};
use horde_rs::StepCounts;
use std::collections::BTreeMap;
use tokio::sync::watch;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Location {
    Country(String),
    Site(String, Option<String>),
}

#[derive(Default)]
pub(super) struct Baseline(BTreeMap<Location, Vec<Option<f64>>>);

impl Baseline {
    pub(super) fn from_phase(report: &PhaseReport<'_>) -> Self {
        let mut baseline = Self::default();
        for row in report.countries.iter().chain(&report.sites) {
            let country = row["country"].as_str().unwrap().to_owned();
            let key = match row.get("site") {
                Some(site) => Location::Site(country, site.as_str().map(str::to_owned)),
                None => Location::Country(country),
            };
            if let Some(steps) = row["steps"].as_array() {
                baseline
                    .0
                    .insert(key, steps.iter().map(|s| s["mean_ms"].as_f64()).collect());
            }
        }
        baseline
    }
}

pub(super) struct Tracker {
    members: BTreeMap<Location, Vec<usize>>,
    previous: Vec<Vec<StepCounts>>,
}

impl Tracker {
    pub(super) fn new(regions: &[Region], steps: usize) -> Self {
        let mut members = BTreeMap::<_, Vec<usize>>::new();
        for (i, region) in regions.iter().enumerate() {
            members
                .entry(Location::Country(region.country.clone()))
                .or_default()
                .push(i);
            members
                .entry(Location::Site(region.country.clone(), region.site.clone()))
                .or_default()
                .push(i);
        }
        Self {
            members,
            previous: vec![vec![StepCounts::default(); steps]; regions.len()],
        }
    }

    pub(super) fn render(
        &mut self,
        names: &[String],
        senders: &[watch::Sender<Vec<StepCounts>>],
        baseline: &Baseline,
    ) -> TextReport {
        let deltas: Vec<_> = self
            .previous
            .iter_mut()
            .zip(senders)
            .map(|(last, tx)| {
                let current = tx.borrow();
                let delta = if last.len() == names.len() && current.len() == names.len() {
                    current
                        .iter()
                        .zip(last.iter())
                        .map(|(new, old)| new.since(*old))
                        .collect::<Option<Vec<_>>>()
                } else {
                    None
                };
                last.clone_from(&current);
                delta
            })
            .collect();

        let mut out = TextReport::empty();
        for (location, members) in &self.members {
            let mut observed = vec![StepCounts::default(); names.len()];
            let mut reporting = 0;
            for delta in members.iter().filter_map(|&i| deltas[i].as_ref()) {
                reporting += 1;
                for (sum, step) in observed.iter_mut().zip(delta) {
                    sum.completed += step.completed;
                    sum.failed += step.failed;
                    sum.total_us = sum.total_us.saturating_add(step.total_us);
                }
            }
            let mut samples = Vec::new();
            for (i, total) in observed.iter().enumerate().filter(|(_, s)| s.completed > 0) {
                let mean = total.total_us as f64 / total.completed as f64 / 1000.0;
                let change = baseline
                    .0
                    .get(location)
                    .and_then(|v| v[i])
                    .filter(|_| reporting == members.len())
                    .map(|ms| mean - ms);
                samples.push((i, mean, change));
            }
            let increased = samples
                .iter()
                .filter_map(|(i, _, change)| change.filter(|v| *v > 0.0).map(|ms| (*i, ms)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i);
            let highlight = increased.or_else(|| {
                samples
                    .iter()
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|s| s.0)
            });
            for (i, mean, change) in samples {
                let s = observed[i];
                if highlight != Some(i) && s.failed == 0 {
                    continue;
                }
                let label = match location {
                    Location::Country(c) => format!("Country {c}"),
                    Location::Site(c, site) => format!(
                        "Site {c} / {}",
                        terminal_label(site.as_deref().unwrap_or("(unspecified)"))
                    ),
                };
                let reason = if s.failed > 0 {
                    "FAIL"
                } else if increased == Some(i) {
                    "SLOWER"
                } else {
                    "SLOWEST"
                };
                let comparison = change
                    .map(|v| format!(", {v:+.2} ms vs first phase"))
                    .unwrap_or_default();
                out.line(format_args!("  {reason} | {label} ({reporting}/{}) | {} | mean {mean:.2} ms{comparison} | {}/{} failed",
                    members.len(), terminal_label(&names[i]), s.failed, s.completed));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_weighted_interval_means_and_lists_failures_only_once() {
        let regions: Vec<Region> = serde_json::from_value(json!([
            {"country":"FR","site":"Paris","grunt":"127.0.0.1:7011","percent":75,"concurrency":2},
            {"country":"FR","site":"Paris","grunt":"127.0.0.1:7012","percent":25,"concurrency":1}
        ]))
        .unwrap();
        let names = ["open".to_owned(), "pay".to_owned(), "end".to_owned()];
        let mut tracker = Tracker::new(&regions, names.len());
        let baseline = Baseline(
            tracker
                .members
                .keys()
                .map(|k| (k.clone(), vec![Some(5.), Some(30.), None]))
                .collect(),
        );
        let sample = |completed, failed, total_us| StepCounts {
            completed,
            failed,
            total_us,
        };
        let channels = [
            watch::channel(vec![
                sample(3, 0, 60000),
                sample(1, 1, 16000),
                sample(0, 0, 0),
            ])
            .0,
            watch::channel(vec![sample(1, 0, 8000), sample(0, 0, 0), sample(0, 0, 0)]).0,
        ];
        let read = |t: &mut Tracker| {
            let mut out = Vec::new();
            t.render(&names, &channels, &baseline)
                .write_to(&mut out)
                .unwrap();
            String::from_utf8(out).unwrap()
        };
        let report = read(&mut tracker);
        for group in ["Country FR", "Site FR / Paris"] {
            assert!(report.contains(&format!(
                "SLOWER | {group} (2/2) | open | mean 17.00 ms, +12.00 ms"
            )));
            assert!(report.contains(&format!(
                "FAIL | {group} (2/2) | pay | mean 16.00 ms, -14.00 ms vs first phase | 1/1 failed"
            )));
        }
        assert!(!report.contains(" | end | "));
        assert!(read(&mut tracker).is_empty());
    }
}
