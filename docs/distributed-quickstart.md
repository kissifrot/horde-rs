# Run a distributed test

The controller divides a test budget across Grunts. Each Grunt runs a configured
GET profile or a named HTTP scenario against its own loopback targets, or a locally installed browser journey. Grunts authenticate
the controller over mutual TLS, and the controller verifies each Grunt's identity.
See the [workload diagram](distributed.md#how-distributed-mode-works).

For a weighted GET test against one HTTPS endpoint from several countries,
see [regional campaigns](campaigns.md).

## Try two Grunts on one machine

Put a Horde binary with distributed support on your PATH and run the
commands from the repository root. See [feature availability](installation.md#feature-availability).
The bundled TLS fixture keys are public test data for this loopback demo. Use separately
provisioned certificates for the [private-network pilot](distributed-pilot.md).

Start the HTTP demo in its own terminal.

```sh
python3 examples/login_server.py
```

Start one Grunt in each of two other terminals. Run the same command in both,
using `7072` in place of `7071` in the second terminal.

```sh
tls=tests/fixtures/grunt-tls
horde grunt --listen 127.0.0.1:7071 --target http://127.0.0.1:8080/ \
  --ca "$tls/ca.der" --cert "$tls/server.der" --key "$tls/server-key.der" \
  --controller-cert "$tls/controller.der"
```

Each Grunt prints its listening address. Port zero lets the OS pick an
available port. Use the printed addresses in the inventory if you change ports.

## Set up the inventory

Create `grunts.json` in the repository root.

```json
{
  "grunts": [
    {"address": "127.0.0.1:7071"},
    {"address": "127.0.0.1:7072", "tls_identity": "localhost"}
  ]
}
```

Create `controller.json` beside it. TLS paths and the inventory path are
relative to the configuration file.

```json
{
  "inventory": "grunts.json",
  "tls": {
    "ca": ["tests/fixtures/grunt-tls/ca.der"],
    "cert": "tests/fixtures/grunt-tls/controller.der",
    "key": "tests/fixtures/grunt-tls/controller-key.der"
  }
}
```

Use the CLI to inspect the inventory and verify the control connection.

```sh
horde inventory --config controller.json list
horde preflight --config controller.json
```

Preflight succeeds when each Grunt responds with an authenticated hello.
Preflight sends no HTTP workload. Once both Grunts are ready, run the test.

```sh
horde controller --config controller.json \
  --requests 41 --concurrency 2 --rate 20 --format text
```

The first Grunt receives 21 requests and the second 20. Each gets one
worker and a target of 10 starts per second.

## Run a named scenario with the inventory

Start the repository's HTTP demo as above and use the same controller
configuration and inventory. Save the following as `grunt-scenario.json`
at the repository root. This example uses the bundled login flow.

```json
{
  "listen": "127.0.0.1:7071",
  "scenarios": {"login": "examples/login.json"},
  "controller_cert": ["tests/fixtures/grunt-tls/controller.der"],
  "tls": {
    "ca": ["tests/fixtures/grunt-tls/ca.der"],
    "cert": "tests/fixtures/grunt-tls/server.der",
    "key": "tests/fixtures/grunt-tls/server-key.der"
  }
}
```

Stop the demo Grunts if they are still running. Start them with
`horde grunt --config grunt-scenario.json`, using a copy of
the config with port `7072` for the second Grunt. Relative scenario paths
are resolved from the Grunt configuration file. The same Grunt can serve
both kinds of profile if its configuration includes `target` and `scenarios`.

```sh
horde preflight --config controller.json --scenario login
```

### Move a local scenario to the controller

For example, these commands each budget five login iterations, with two workers
and a target of four iteration starts per second. The second uses the controller
and named scenario configured above.

```sh
horde --scenario examples/login.json -n 5 -c 2 --rate 4
horde controller --config controller.json --scenario login --iterations 5 -c 2 --rate 4 --format text
```

| Setting | Local scenario | Distributed scenario |
| --- | --- | --- |
| Scenario source | Path to a JSON file | Name installed on each participating Grunt |
| Iteration count | `-n 5` | `--iterations 5` shared across Grunts |
| Report | Text by default, `--json` for JSON | JSON by default, `--format text` for text |
| Failure threshold | `--max-failure-rate` measures failed iterations | Same, across participating Grunts |
| Latency threshold | `--max-step-p95-ms` checks each step's p95 | `--max-p95-ms` checks the merged p95 of whole iteration durations, including waits |

For a remote fleet, use the [Ansible deployment guide](scenario-deployment.md).

The controller checks the installed scenario and its budget on each
assigned Grunt before starting any iterations. Install the same JSON file
on each Grunt. Environment variables referenced by the scenario are read
locally when the Grunt starts. Each possible HTTP step URL must resolve at validation time to a literal
loopback IP after substitution, including URLs supplied by variant rows. Steps can use forms, cookies and response data in
later headers or bodies. Automatic redirects and HTTP proxies are disabled
for distributed HTTP scenarios. An HTTP profile supports up to eight steps.

Here the first Grunt receives three iterations and the second receives two.
`--rate` counts iteration starts per second. The report includes per-step
completed, failed and skipped counts and merged latency percentiles.

## Run a browser journey on Grunts

Add a `browser_scenarios` entry to each Grunt configuration and restart
the service after installing the same scenario bytes on each host:

```json
{"browser_scenarios": {"cart": "scenarios/browser-cart.json"}}
```

Paths are relative to the configuration file. Supply any referenced environment
variables to the Grunt service. Install Node.js 20+, `playwright-core` and
Chromium following the [browser setup](scenarios.md#browser-journeys).
Node must resolve the package from the service working directory or
`NODE_PATH`. The Grunt also honors `HORDE_CHROMIUM_PATH`.

A browser profile opts the Grunt into executing the installed journey with the
browser's network access, including redirects, embedded frames and subresources.
Install trusted journeys and configure network access for their intended targets.
The controller selects the profile by name. Credentials, selectors and visited
URLs stay on the Grunt. For the bundled demo, serve the demo shop on each Grunt.

```sh
horde preflight --config controller.json --scenario cart
horde controller --config controller.json --scenario cart --iterations 2 -c 2 --rate 1 --deadline 60
```

The named preflight checks each peer by starting Node, loading Playwright and
launching and closing Chromium. Each failed peer reports the first unavailable
dependency in its `error` field. The probe visits no scenario URLs. Results
are shared for one second across concurrent checks. A controller run checks
all assigned peers before starting work.

Each iteration launches a fresh browser session. The report includes iteration
duration (including browser startup and shutdown) and timings for each
numbered action. Failed actions stop the iteration and later steps are counted
as skipped. Browser profiles support up to 64 steps, with a ten-second action
timeout. The Grunt allows 60 seconds for the whole browser run by default.
To allow two minutes, set `"browser_run_deadline_seconds": 120` in the Grunt
configuration and restart it. Use a longer controller deadline (for example
`--deadline 150`) to allow time for preflight and result collection.

## Manage peers

Use `inventory add` and `inventory remove` to update the list of peers for
the next run. For example, remove the second Grunt and add it back.

```sh
horde inventory --config controller.json remove 127.0.0.1:7072
horde inventory --config controller.json add 127.0.0.1:7072=localhost
```

Both `controller` and `preflight` use the same `--config` file. To supply
TLS settings on the command line, use `--inventory grunts.json` to load the
peer list or repeat `--grunt` with each address. Pass the request budget
and rate as controller options. See the [private-network configuration](distributed-pilot.md#run-and-verify).

The Grunt profile uses a fixed HTTP(S) target with a literal loopback IP
and disables redirects. Certificates are DER and keys are PKCS#8 DER.
Each Grunt authorizes the controller leaf certificate it was configured with.

## Interpret the result

The controller emits JSON by default. Add `--format text` for a terminal
summary of the completed budget, merged percentiles, per-Grunt states and CI thresholds.
It returns a nonzero exit code for partial runs or failed configured thresholds.
On interruption it requests cancellation concurrently and keeps metrics from
validated completed Grunts. Unconfirmed Grunts are reported as missing.

## Use a private control network

To opt into private control connections, set `grunt --listen` to the exact
private address of the Grunt and repeat `--allow-controller-ip` for each allowed
controller source IP. Start the controller with `--private-network` and the
explicit private Grunt addresses in `--grunt`. IPv4 RFC 1918 addresses and IPv6
ULA addresses are accepted. A wildcard bind or an empty private peer list is
rejected. The IP check applies before TLS, and each peer still needs an
authorized controller certificate. Use certificates issued for the pilot
machines. Set the expected TLS identity per Grunt with
`--grunt 10.0.0.21:7071=grunt-a.example.test`. The controller connects to the
socket address and checks the certificate's DNS SAN against the identity.
DNS resolution is unnecessary for that identity. In private mode, omitting
the suffix defaults to the socket's IP. The certificate must then contain
that address in an IP SAN, including for IPv6. An IP string in a DNS SAN is
insufficient. A bare loopback address defaults to `localhost`.
`--server-name` sets a fallback for entries without an explicit identity.
Private entries must resolve to distinct expected identities. Issue each
Grunt a leaf certificate for its own identity.

For a complete setup across three machines and certificate rotation, see the [private-network pilot](distributed-pilot.md). For protocol details and design notes, see [Distributed mode](distributed.md).
