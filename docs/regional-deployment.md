# Deploy two Grunts and verify their traffic at the API

This example uses a Paris VM and a Montréal VM to exercise one HTTPS endpoint
you operate. The same deployment works with other locations. Horde's
distributed mode uses Grunt addresses and TLS identities. The regional
campaign command additionally uses a two-letter country label and an optional site label per
Grunt. Multiple Grunts can share a country or site.

## Prepare the hosts

| Host | Private control address (example) | Public traffic |
| --- | --- | --- |
| Controller | `10.20.0.10` | Connects to the Grunts over the private network |
| Paris Grunt | `10.20.0.21:7071` | Dedicated public egress IP in the Paris deployment |
| Montréal Grunt | `10.20.0.22:7071` | Dedicated public egress IP in the Montréal deployment |
| API | Separate host with a trusted HTTPS certificate | Accepts connections from both Grunts |

Provision each VM in the chosen provider region. Record its region and its
assigned public IP (or regional NAT gateway IP) from the provider inventory.
Keep these values for the final check. Route the control connection over a
private LAN or VPN and the API traffic through each VM's regional egress. A
shared VPN exit would make both locations appear as one source at the API.

Install the same Horde build on the controller and both Grunts, with
`distributed-transport` enabled. On the controller, save this as `grunts.json`,
substituting the private IPs assigned to your VMs:

```json
{"grunts":[{"address":"10.20.0.21:7071"},{"address":"10.20.0.22:7071"}]}
```

Use that inventory to [issue the three control certificates](distributed-pilot.md#find-the-private-addresses-and-issue-certificates).
The Grunt certificates in this example have private IP SANs. Put `ca.der`,
`cert.der` and the machine's own `key.der` beside each configuration file.
Copy the public controller leaf to each Grunt as `controller.der`.
Allow TCP 7071 on both Grunts from the controller's private source IP.

## Prepare an observable HTTPS endpoint

For a self-contained smoke test, add this log format inside the API server's
NGINX `http` block and the location inside its existing TLS `server` block.
This example uses a direct IPv4 HTTPS listener. Use a DNS name and certificate
you control. Replace `CONTROLLER_FINGERPRINT` with the lowercase hex digest
printed by `openssl dgst -sha256 cert.der` on the controller.

```nginx
# http block
log_format horde_region escape=json
  '{"run":"$arg_run","method":"$request_method","ip":"$remote_addr","status":$status}';

# TLS server block
location = /horde-region-check {
    access_log /var/log/nginx/horde-region.jsonl horde_region;
    add_header Horde-Campaign-Controller "CONTROLLER_FINGERPRINT";
    default_type text/plain;
    return 200 "ok\n";
}
```

Validate and reload the configuration with `sudo nginx -t && sudo nginx -s reload`.
If the real API sits behind a CDN or reverse proxy, collect the equivalent log
at the first trusted ingress that sees the connecting client's IP. An origin
log containing the proxy's IP or an unverified forwarded header cannot
establish where the traffic entered.

## Start the Grunts and run one campaign

Pick a fresh run identifier and substitute it for `smoke-001` in all three
target URLs below (the two Grunt configs and the campaign plan). On both
Grunts, save this as `grunt.json` beside the certificates. Set `listen` to
the machine's own address from the inventory. Use the same HTTPS URL on
both, and replace `192.0.2.25` with the API's actual destination IP. Include
all IPs that its hostname can resolve to on that Grunt.

```json
{
  "listen": "10.20.0.21:7071",
  "allow_controller_ip": ["10.20.0.10"],
  "controller_cert": ["controller.der"],
  "tls": {"ca":["ca.der"], "cert":"cert.der", "key":"key.der"},
  "campaign_target": {
    "url": "https://api.example.test/horde-region-check?run=smoke-001",
    "allowed_ips": ["192.0.2.25"]
  }
}
```

Run `horde grunt --config grunt.json` on each VM and leave it running.
Each sends a HEAD request to the API to verify authorization, then prints its
private listening address.

On the controller, place `controller.json` beside the inventory and credentials:

```json
{
  "inventory": "grunts.json",
  "private_network": true,
  "tls": {"ca":["ca.der"], "cert":"cert.der", "key":"key.der"}
}
```

Save the following as `campaign.json`. This small run targets nine GETs from
Paris and three from Montréal.

```json
{
  "url": "https://api.example.test/horde-region-check?run=smoke-001",
  "regions": [
    {"country":"FR","site":"Paris","grunt":"10.20.0.21:7071","percent":75,"concurrency":2},
    {"country":"CA","site":"Montréal","grunt":"10.20.0.22:7071","percent":25,"concurrency":1}
  ],
  "phases": [{"name":"smoke","rate":4,"seconds":3}]
}
```

```sh
horde preflight --config controller.json &&
horde campaign --config controller.json --plan campaign.json > report.json
```

## Verify both sources

Copy the API's `horde-region.jsonl` access log beside `report.json`. On the
controller, set the three variables below to the run identifier and the two
public egress IPs you recorded in the provider inventory. The addresses
shown here are examples. The first command counts successful GETs observed by
the API for this run, including any unexpected source. The second associates
each site's reported HTTP 200 count with its independently recorded IP.

```sh
run=smoke-001
paris_ip=198.51.100.10
montreal_ip=203.0.113.20

jq -n --arg run "$run" '
  reduce (inputs | select(.run == $run and .method == "GET" and .status == 200))
    as $r ({}; .[$r.ip] += 1)
' horde-region.jsonl > observed.json

jq -e --arg fr "$paris_ip" --arg ca "$montreal_ip" '
  select(.partial == false and $fr != $ca)
  | .phases[0].regions
  | map({key: ({"Paris":$fr,"Montréal":$ca}[.site]), value: .metrics.status_codes["200"]})
  | from_entries
  | select(length == 2 and all(.[]; type == "number" and . > 0))
' report.json > expected.json &&
jq -en --slurpfile actual observed.json --slurpfile expected expected.json '
  $actual[0] == $expected[0]
'
```

A passing comparison prints `true` and exits zero. For the full smoke budget,
`observed.json` will contain nine successes for the Paris egress IP and three
for Montréal. Slow requests can reduce the achieved counts. Use the report
to inspect failures or a shortfall. HEAD probes are excluded. If both Grunts
exit through the same gateway, one IP is missing, or an unexpected IP appears,
the check fails. The combination of regional infrastructure records and
ingress observations establishes the regional network exits used by the run.
