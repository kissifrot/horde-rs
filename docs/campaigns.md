# Run a distributed campaign

A single controller can run a series of GET tests or [named customer journeys](#run-a-named-customer-journey)
and compare results for Grunts in the same or different countries. Deploy
each Grunt at the site whose network path you want to measure. Verify its actual egress
in the API access logs when setting up the fleet.

For a complete deployment, follow [Deploy two Grunts and verify their traffic at the API](regional-deployment.md). Paris and Montréal are example locations.

## Configure a GET campaign target

Start with the [private-network pilot](distributed-pilot.md) to set up the
controller configuration, inventory and mutual TLS identities. Install the same
campaign-capable Horde build on all machines. To build this checkout, run
`cargo build --release --features distributed-transport` and use `target/release/horde`.

On the API, configure a successful HEAD response on the exact endpoint to
include the header `Horde-Campaign-Controller`. Its value is the lowercase
SHA-256 hex digest of the authorized controller's DER leaf certificate.
For example, obtain the value with `openssl dgst -sha256 controller.der`.
The API continues to serve GET requests normally.

On each Grunt, add the following field to its JSON configuration. Replace the
URL and example addresses with your endpoint and the IPs it can resolve to
in that region. Configure one controller leaf certificate on each Grunt.

```json
"campaign_target": {
  "url": "https://api.example.test/catalog",
  "allowed_ips": ["192.0.2.25"]
}
```

Restart each Grunt. It verifies the HTTPS certificate and the authorization
header before listening. The probe and the workload disable proxies and
redirects and check resolved addresses against the local IP list. The grant
lasts for the Grunt process lifetime. Stop the Grunts to revoke an active
grant, and update the header before restarting after a certificate rotation.
For a local demo, an HTTP URL with a literal loopback IP and that IP in
`allowed_ips` can serve as the campaign target.

## Run a Paris–Lyon–Montréal spike

Save this plan as `campaign.json`, using the Grunt socket addresses from your
inventory. The URL must match the installed endpoint on every participating
Grunt, including its path and query.

```json
{
  "url": "https://api.example.test/catalog",
  "regions": [
    {"country": "FR", "site": "Paris DC1", "grunt": "10.20.0.21:7071", "percent": 50, "concurrency": 4},
    {"country": "FR", "site": "Lyon DC2", "grunt": "10.20.0.23:7071", "percent": 25, "concurrency": 2},
    {"country": "CA", "site": "Montréal", "grunt": "10.20.0.22:7071", "percent": 25, "concurrency": 2}
  ],
  "phases": [
    {"name": "baseline", "rate": 8, "seconds": 10},
    {"name": "event", "rate": 40, "seconds": 20},
    {"name": "recovery", "rate": 8, "seconds": 10}
  ]
}
```

```sh
horde campaign --config controller.json --plan campaign.json > report.json
```

The event phase targets 20 starts/s in Paris, 10 in Lyon and 10 in Montréal. Rates are
whole requests per second. Fractional shares are rounded down and the leftover
starts are assigned by largest remainder, breaking ties in plan order. Every
region must receive at least one start/s in each phase. Percentages must total
100 across the whole plan. Each Grunt address appears once. Each allocation
has its own concurrency and percentage. The optional `site` is a free-form
city, datacenter or other location label. Grunts can share a country and a
site. The report keeps a separate row for each Grunt address, including
when a site label is omitted.

Each phase starts the regions concurrently and allows in-flight requests to
finish before the next phase. Network latency can offset regional starts.
The phase duration limits new starts and each region also has a request cap
of its assigned rate times the phase duration. Slow responses can reduce the
achieved load. The controller checks all phase budgets before sending work.
The current Grunt limits are 1–8 workers, at most 1,000 starts/s and 10,000
requests per regional phase, and durations of 1–59 seconds. Allow room in
the Grunt's 60-second run deadline for in-flight requests to finish.

## Compare sites and countries

Open your saved campaign JSON in the [local report viewer](https://kissifrot.github.io/horde-rs/#campaign-report)
to compare phases, sites, countries and individual steps. The browser reads the
files in memory and clears them when you remove the reports or leave the page.
Select an optional **After** report in the same unit (requests or journeys) to compare matching
phase, location and step names. Set minimum increases for p95 latency (default 20 ms)
and failure rate (default 1 percentage point). A positive increase at or above
either threshold highlights the row. Select **Regressions only** to hide other
rows. Use zero to flag any increase in that metric. The mean latency remains
available for context.
Unmatched rows and groups with incomplete coverage retain their available
measurements and are excluded from regression flags.

Follow the campaign in the terminal:

```sh
horde campaign --config controller.json --plan campaign.json --format text
```

During the phase, text mode writes a progress table to stderr once per second.
It shows the time remaining in the planned start window and, for each country
and site, completions per second and the percentage of those completions that
failed since the previous update. The Grunts column shows how many supplied
counts for that interval. A group with no measurements shows `n/a`; a group
with zero completions shows zero throughput and an unavailable failure rate.
The timer can reach zero while in-flight requests finish. A phase that
finishes in under a second goes straight to its results.

Use the same Horde build on the controller and Grunts for live counters.
Older Grunts can finish the campaign using the original control protocol.
Their in-flight counts are unavailable.

As soon as the controller collects a phase’s results, it prints its table and
flushes stdout, including when piped to another command. The campaign status
appears after the last table. Each phase has country totals and site rows with target and achieved requests/s,
failure percentage and p95 in milliseconds. The Grunts column shows reporting
versus assigned agents (for example, `2/3`). Unavailable measurements appear
as `n/a`.

JSON is emitted once at the end of the campaign. It is the default output and can also be selected with `--format json`.
Each phase contains three arrays. `regions` holds the detailed Grunt rows,
`sites` groups Grunts by country and site, and `countries` groups all Grunts
in each country. Within each country, Grunts without a site label appear
together under `"site": null`.

```sh
jq -r '.phases[] | .name as $phase |
  ((.countries[] | ["country", .]), (.sites[] | ["site", .])) |
  .[0] as $level | .[1] |
  [$phase, $level, .country, (.site // ""), .reporting_grunts, .grunts,
   (.target_rps // .target_iterations_per_second), (.requests_per_second // .iterations_per_second), .failure_rate_percent, .p95_ms] | @tsv' report.json
```

Group throughput divides total confirmed completions by the longer of the
planned phase duration and the longest reported run in the group. Failure
percentage uses total failed and completed requests. The p95 comes from
the merged latency histograms of reporting Grunts. A partial group shows
how many Grunts reported out of those assigned. When none reported,
throughput, failure percentage and p95 are null.

## Compare individual Grunts

```sh
jq -r '.phases[] | .name as $phase | .regions[] |
  [$phase, .country, (.site // ""), .grunt, .status, (.target_rps // .target_iterations_per_second), (.requests_per_second // .iterations_per_second),
   .metrics.completed, .failure_rate_percent, .p95_ms] | @tsv' report.json
```

Compare Paris and Lyon within the event phase, then compare each site's
event row with its baseline and recovery rows. Achieved throughput is completed
requests divided by the longer of the phase duration and the local measured
run time. The p95 is an approximate HDR histogram percentile in milliseconds
and includes failures. The failure percentage uses completed requests as the
denominator, so Grunts can be compared at different volumes. The
metrics also include HTTP status counts.

A missing or rejected Grunt makes the report partial and stops subsequent
phases. An interruption also stops the campaign. The controller returns a
nonzero exit code and keeps confirmed results. HTTP failures in a completed
run appear in its metrics.

## Run a named customer journey

Use `scenario` in place of `url` to run a profile installed on each Grunt.
The [shop-basket journey](../examples/shop-basket.json) signs in to the demo
shop, adds two items and checks the basket after removing one. Its variants
represent newsletter and social traffic.

For a local rehearsal, [serve the demo shop](scenarios.md#replay-a-customers-basket-edit)
on each Grunt. To measure a shared deployment from several sites, serve the
same shop at one URL reachable by all browsers and replace the two loopback
URLs in the example with that deployment's URLs before distributing it.
Copy identical scenario bytes to `scenarios/shop-basket.json` on each Grunt.
Set `"browser_scenarios": {"shop-basket": "scenarios/shop-basket.json"}` in
its configuration and `HORDE_PASSWORD=password` in the Grunt service
environment for the demo. Restart the services with the
[browser dependencies](scenarios.md#browser-journeys) installed. For a named HTTP scenario, use the Grunt's `scenarios` map and
its existing loopback target rules. Campaigns select the locally installed
profile by name. The GET profile's `campaign_target` is optional here.

```json
{
  "scenario": "shop-basket",
  "regions": [
    {"country":"FR","site":"Paris","grunt":"10.20.0.21:7071","percent":75,"concurrency":4},
    {"country":"CA","site":"Montréal","grunt":"10.20.0.22:7071","percent":25,"concurrency":2}
  ],
  "phases": [
    {"name":"baseline","rate":4,"seconds":10},
    {"name":"peak","rate":8,"seconds":20}
  ]
}
```

```sh
horde campaign --config controller.json --plan campaign.json --format text
```

At the peak, Paris targets six **journey starts/s** and Montréal two. Each
Chromium iteration uses a fresh browser session and one local variant row.
A worker finishes its journey before taking another, so a long checkout can
produce fewer starts than the target. Starts stop at the phase time limit;
the next phase waits for in-flight journeys. For long browser journeys,
configure `browser_run_deadline_seconds` on each Grunt and allow extra
collection time with `horde campaign --deadline 150` (seconds per phase).

All participating Grunts must pass the named preflight with the same scenario
revision before each phase. A revision change stops the campaign. Live tables
show completed journeys/s and failed journeys by country and site. The phase
p95 covers complete iterations, including waits and browser startup/shutdown.
JSON has `budget_unit: "iterations"`, `iteration_budget`,
`target_iterations_per_second` and `iterations_per_second`. A failed action
counts as one failed journey. Per-phase totals include confirmed Grunt results.

### Locate a slow or failing step

For a named journey, the text report prints a step table for each country
and site at the end of each phase. Read down the steps in execution order.
For example, if the basket check was reached 100 times and failed 12 times,
the next step has 12 skipped journeys attributable to that failure. Compare
the basket check's p95 across sites in the same phase to see where it slowed.

In JSON, each confirmed Grunt row and each site and country summary has a
`steps` array. Each step reports its name, `completed` (executions including
failures), `failed`, `skipped`, `failure_rate_percent` and `p95_ms`. The
failure percentage uses executions that reached that step. The p95 merges
their latency histograms, including failed executions. Both values are null
for a step nobody reached. In a partial phase, counts cover confirmed
journeys only; the summary's Grunt coverage identifies missing data.

### Spot step slowdowns during a phase

With `--format text`, named HTTP and browser journeys send measurements as each
step finishes, even during an unfinished journey. Under each one-second progress
table, Horde highlights steps for each country and site:

- `FAIL` lists every step that failed during the interval and shows failed
  executions over executions that reached that step.
- `SLOWER` identifies the largest positive increase in mean latency relative
  to the same step and group in the first phase. Use a representative first
  phase as the baseline. The display includes the absolute change in ms.
- Without a measured increase, `SLOWEST` identifies the highest observed mean.
  A step that also failed appears once under `FAIL`.

Means are weighted by step executions. Coverage (for example `2/3`) indicates
which Grunts supplied interval counters. Baseline comparisons require full
coverage for the group. Skipped steps and operations still waiting for a
response have no new latency sample. The final phase tables give the merged
p95. Older Grunts negotiate their existing progress protocol and contribute
only the measurements they support.
