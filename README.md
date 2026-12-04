# Horde

<img src="docs/horde-logo.svg" width="120" height="120" alt="Horde logo">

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
inventories, check their authenticated control connections and preview a test
budget. Start the workload from the CLI.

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

[GPL-3.0-only](LICENSE). The [Horde logo](docs/horde-logo.svg) is dedicated to
the public domain under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/).
