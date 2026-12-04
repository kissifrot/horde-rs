# Install Horde

The installer supports Linux (AMD64 and ARM64) and macOS 15+ (Apple Silicon).

```sh
/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/kissifrot/horde-rs/main/install.sh)"
```

The installer puts `horde` in `$HOME/.local/bin`. Add that directory to your
PATH if needed. The installer checks the GitHub Latest release first, then looks for the
most recently published compatible stable release if needed. It selects a compatible RC if no stable release is available.
To install a specific stable version or RC, pass the tag after `--`. Set
`HORDE_INSTALL_DIR` to change the installation directory.

## Release downloads

For Debian or Ubuntu on AMD64, download `horde-rs_0.2.0_amd64.deb` and
`SHA256SUMS` from the same release. From the download directory, run:

```sh
sha256sum --ignore-missing -c SHA256SUMS && sudo apt install ./horde-rs_0.2.0_amd64.deb
horde --version
```

The stable binary prints `horde 0.2.0`. Use the arm64 package on ARM64.

### Linux and macOS prereleases

Get the package or standalone executable for your architecture from
[GitHub Releases](https://github.com/kissifrot/horde-rs/releases). Use
`dpkg --print-architecture` to check whether to select `amd64` or `arm64`.
Download `SHA256SUMS` alongside the asset and verify it before installing.
For the immutable `v0.1.0-rc.1` release, GitHub changed the `~` in
the package asset names to a dot. Normalize those two names in the
checksum input when verifying this release. For example, on AMD64:

```sh
sed 's/~rc\./.rc./g' SHA256SUMS | sha256sum --ignore-missing -c -
sudo apt install './horde-rs_0.1.0.rc.1_amd64.deb'
horde --version
```

For later prereleases, verify with `sha256sum --ignore-missing -c SHA256SUMS`.

The standalone file contains the same executable as the package.
It can be run directly with `chmod +x horde-linux-amd64` followed by
`./horde-linux-amd64 --version`.

The Linux package installs `horde` in `/usr/bin`. Start Grunts explicitly
when following the [distributed quickstart](distributed-quickstart.md).

## Feature availability

The packaged Linux and macOS builds include the distributed CLI.
For MCP, choose a source build with the `mcp` feature. Choose both
`mcp` and `distributed-transport` for distributed MCP tools.
See the [source build options](development.md#build-from-source).

## HTTPS certificates

For HTTPS workloads, Horde uses the platform's trust store. For local testing,
you can use a self-signed certificate that the platform trusts, provided it
matches the target hostname or IP address.

On Linux, Horde's TLS stack rejects RSA keys below 2048 bits used to
authenticate TLS peers or to sign certificates in the verified chain. It also
rejects unsupported curves such as P-224, SHA-1 and MD5 signatures used to
authenticate the chain, and the known compromised eMudhra intermediate keys.
A trusted root's self-signature is outside chain verification.
[RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0382.html)

On macOS, Horde uses Apple's native certificate verifier and its system
distrust policy. [Apple's certificate requirements](https://support.apple.com/en-us/103769)
[Apple's eMudhra advisory](https://support.apple.com/en-us/149555)

## Troubleshooting

| Symptom | What to check |
| --- | --- |
| `horde: command not found` after installation | For the default installer location, run `export PATH="$HOME/.local/bin:$PATH"` and then `horde --version`. Add the export to your shell startup file to keep it for new terminals. |
| Python reports “Address already in use” on port 8080 | Stop the previous demo with Ctrl+C, or choose another port in both terminals. For the first test, replace 8080 in the server command and target URL. For the login demo, use `python3 examples/login_server.py --port 8081` and update `variables.base_url` in the scenario. |
| `horde --help` has no `mcp` command | Follow the [MCP source build instructions](development.md#build-from-source) and point the client at that executable. Run `command -v horde` to check which binary your shell uses. |
| `horde preflight` fails | Run `horde inventory --config controller.json list` and compare the addresses with the listening address printed by each Grunt. For TLS errors, check the configured CA, the Grunt certificate identity and the controller certificate authorized by the Grunt. See the [distributed quickstart](distributed-quickstart.md#set-up-the-inventory). |
