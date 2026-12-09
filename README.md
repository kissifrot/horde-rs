# Horde

<img src="site/horde-logo.svg" width="120" height="120" alt="Horde logo">

For the Horde! Horde is an HTTP load-testing tool written in Rust. Test a
single endpoint, replay a multi-step scenario, or split a request budget
across Grunts. A Grunt is an agent that runs its share of a distributed test.

[Visit the Horde camp](https://kissifrot.github.io/horde-rs/) for an interactive introduction in English or French.

## Quick start

Install Horde on Linux (AMD64 or ARM64) or macOS 15+ (Apple Silicon).

```sh
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/kissifrot/horde-rs/main/install.sh)"
```

The installer puts `horde` in `$HOME/.local/bin`. Add that directory to your
PATH if needed. See the [installation guide](docs/installation.md) for
packages and version selection.

**Terminal 1** — Start a local server with Python 3, serving an empty temporary
directory. Leave it running while you try the next command.

```sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory "$(mktemp -d)"
```

**Terminal 2** — Send five requests to your server.

```sh
horde -n 5 http://127.0.0.1:8080/
```

Look for `Completed requests: 5`, `Failed requests: 0` and `200: 5` under
HTTP status codes. Press Ctrl+C in terminal 1 to stop the server. Only send
load to services you are authorized to test.

## Which mode should I choose?

| Mode | Where traffic starts | What it can reach | What you measure |
| --- | --- | --- | --- |
| Standalone HTTP | The machine running `horde` | An HTTP(S) URL reachable from that machine | Request latency for a single URL, or iteration and step timings for a scenario |
| Distributed HTTP | Each Grunt you deploy | A literal loopback IP on that Grunt | Merged request or scenario timings across agents |
| [Distributed campaign](docs/campaigns.md) | Grunts at the sites you select | An authorized HTTPS endpoint or a locally installed HTTP/browser scenario | Achieved throughput, failures and p95 by Grunt, with country and optional site labels, for each phase of a traffic spike |
| Browser journey | Chromium on the local machine or on each participating Grunt | Sites reachable by that browser | Action timings and total journey duration, including browser startup and shutdown |

For a single-controller deployment, see [Deploy two Grunts and verify their traffic at the API](docs/regional-deployment.md).

### Compare the same API from Paris and Montréal

Use two machines you provide, one with internet egress in Paris (France) and
one in Montréal (Canada). Install the same Horde version on both. In a terminal
on each machine, set `region=paris` or `region=montreal` respectively, then run
the following in the same time window. Replace the example URL on both machines
with the same API endpoint you are authorized to test.

```sh
url='https://api.example.test/catalog'
horde -n 100 -c 4 --rate 5 --json "$url" > "${region:?set region to paris or montreal}.json"
```

Each machine sends 100 requests at a target of 5 starts per second. Together
they target 10 starts per second while both runs are active. Copy `paris.json`
and `montreal.json` into one directory and compare them with `jq`:

```sh
jq -r '([input_filename, .completed, .failed, .requests_per_second, .latency_ms.p95] | @tsv)' paris.json montreal.json
```

Each row gives the filename, completed requests, failures, achieved requests
per second and p95 latency in milliseconds. Check that both runs completed
100 requests and compare failures and achieved rates first. At comparable
load, a higher p95 in Montréal means the slow end of the response times was
higher from that host during the test. Failed requests also contribute to p95.

## Usage guides

| If you want to | Read |
| --- | --- |
| Test a URL, set a rate or send a request body | [CLI and reports](docs/cli.md) |
| Replay a login flow with cookies or variables | [HTTP scenarios](docs/scenarios.md) |
| Exercise buttons, fields and JavaScript in Chromium | [Browser journeys](docs/scenarios.md#browser-journeys) |
| Make a CI job fail on errors or slow responses | [CI thresholds](docs/cli.md#ci-thresholds) |
| Split a test across agents | [Distributed quickstart](docs/distributed-quickstart.md) |

For setup problems, see [troubleshooting](docs/installation.md#troubleshooting).
For HTTPS targets, see [certificate trust](docs/installation.md#https-certificates).

## Run a scenario

The login example needs a server that accepts the demo credentials and
issues a session cookie. Get the examples with Git if you installed only
the executable.

```sh
git clone https://github.com/kissifrot/horde-rs.git
cd horde-rs
```

From the repository root, run `python3 examples/login_server.py` in terminal 1.
In terminal 2, change to the same repository root and run the following.

```sh
horde --scenario examples/login.json --validate
horde --scenario examples/login.json -n 4 -c 2 --json
```

`--validate` checks the JSON without sending HTTP requests. For a scenario,
`-n` counts iterations and `-c` sets the maximum number of virtual users.

## Local MCP server

The prebuilt packages include the distributed CLI. For MCP,
[build with the `mcp` feature](docs/development.md#build-from-source).
Configure your client to launch that binary over standard
input and output with `horde mcp`. Try asking it to draft and validate a
scenario for the local login form or explain a JSON report.

With distributed support enabled, the client can manage named Grunt
inventories, check their authenticated control connections, preview test budgets and
prepare weighted campaign plans. It can summarize campaign results by site and country. Start the workload from the CLI.

## Run a distributed test

A controller authenticates Grunts over mutual TLS, splits a budget and merges
their results. Each Grunt runs a configured GET profile or a named HTTP
scenario against targets on its own loopback interface.

See [remote scenario deployment](docs/scenario-deployment.md) to publish a
scenario to your Grunts, or [MCP setup and examples](docs/mcp.md) to
manage inventories through an assistant.

## Release downloads

See the [package and checksum instructions](docs/installation.md#release-downloads).

## Development

See the [development guide](docs/development.md) for source builds,
feature flags, tests, benchmarks and release packaging.

## License

[GPL-3.0-only](LICENSE). The [Horde logo](site/horde-logo.svg) is dedicated to
the public domain under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
