# Scanner suite wave 19 (lane: scanner suite)

Local only, v0.1, no push. English only. Output is **one JSON
schema** (`unified-scanner-suite/1`); there is no CSV/text output.

## Clean-room / licence discipline

Behaviour patterns only, from public documentation. No code,
fingerprint database, probe file, or template content copied.

| Reference tool | Licence | What was pattern-copied (behaviour) | What was NOT copied |
|---|---|---|---|
| nmap | NPSL (not OSI; derivative-work restrictions) | discovery, connect scan, service/version, OS heuristic, timing templates -T0..-T5, UDP states | code, `nmap-service-probes`, `nmap-os-db`, scripts |
| httpx (ProjectDiscovery) | MIT (per task brief) | HTTP probe fields: status/title/tech/favicon hash/redirects/headers/body hash/TLS/JARM-equivalent | code, fingerprint data |
| naabu | MIT | fast bounded connect scanning, rate/concurrency | code |
| masscan | AGPL-3.0 | rate-limited high-concurrency concept only (capped far lower) | code, packet engine |
| dnsx | MIT | record-type suite + wildcard filtering | code |
| subfinder | MIT | passive sources + wordlist pattern | code, source credentials |
| nuclei | MIT | template matchers/extractors concept, own safe templates | code, template library |
| testssl.sh | GPL-2.0 | TLS fact reporting via existing `tls`/`tls_depth` | code, client-simulation data |
| IANA registries | public registry facts, attribution IANA | protocol numbers 0-255, service/port assignments, RFC 6335 ranges | n/a (facts) |

## How many protocols exist / registry coverage (honest counts)

- IP protocol numbers: 256 total (0-255). Embedded registry:
  **144 assigned, 109 unassigned (144-252), 2 experimental
  (253-254), 1 reserved (255)**.
- Directly scannable without privilege: **2** (TCP connect, UDP
  probe). **143 assigned protocols are permission-required**
  (raw sockets: ICMP, SYN, SCTP, DCCP, UDPLite, GRE, ESP, routing
  protocols, ...): labelled, fail-closed, never faked. SCTP/DCCP
  additionally have no std socket API in Rust.
- Service/port snapshot embedded: **425 entries** (271 TCP,
  118 UDP, 16 SCTP, 20 DCCP), curated-major from IANA assignments.
  This is not the full IANA file (thousands of entries); ports not
  in the snapshot are labelled by RFC 6335 range
  (`system` 1-1023, `user-registered` 1024-49151,
  `dynamic-private-unassigned` 49152-65535, port 0 `reserved`)
  plus `not-in-embedded-snapshot`, never guessed.
- Probe coverage of embedded services: **121 specific-probe
  (28.5%)** (http/https/dns/ssh/smtp/ftp/pop3/imap/ldap/snmp/ntp/
  tftp/kerberos/mysql/postgres/redis/mongodb/rdp/smb/mqtt/amqp/
  kafka/modbus/bacnet/coap/stun/sip/rtsp/radius/syslog/diameter/
  git/rsync/rpc/netbios/whois/finger/gopher/echo/discard/time/
  bgp/openvpn/wireguard/mdns/ssdp/quic/tls-dns/...), **304
  generic-probe**, generic coverage **100%** (every TCP service
  gets connect+banner, every UDP service a protocol/generic
  payload; unknown services labelled unknown).

## Row-by-row inventory

| # | Capability | Implementation | Surface | Status |
|---|---|---|---|---|
| 1 | Host discovery TCP ping | `suite::discover_host` (443/80/22/53, refused = up) | suite JSON `discovery` | live loopback |
| 2 | ICMP echo | `suite::icmp_ping_status` | `discovery.probes` | permission-required, fail-closed |
| 3 | TCP connect scan | existing `portscan::scan_ports` (PR2 net fixes preserved) | `tcp` | live loopback |
| 4 | SYN raw scan | `suite::syn_scan_status` | `syn_scan` | permission-required, fail-closed |
| 5 | UDP probe + payloads | `suite::udp_scan` (DNS/NTP/SNMP/TFTP/NetBIOS/SSDP/SIP/CoAP/STUN/IKE/DHCP/syslog/RADIUS/generic) | `udp` | live loopback open+closed |
| 6 | SCTP/DCCP | registry entries + probe kinds | `registry_coverage` | permission-required (no std socket) |
| 7 | Service/version/banner DB | `suite::identify_service` + `checks::fingerprint_banner` + `registry::SERVICES` | `services` | live loopback SSH/SMTP/HTTP |
| 8 | OS fingerprint heuristic | `suite::os_fingerprint` (TTL/window/options/banner, `heuristic:true`) | `os_guesses` | fixture + banner live; TTL/window need raw capture (labelled) |
| 9 | HTTP probing httpx-style | `suite::http_probe` status/title/tech/headers/redirect chain/body SHA-256/favicon hash | `http` | live loopback |
| 10 | HTTPS + TLS cert | `tls_depth::https_get_raw` (verified) + `tls::inspect_tls` | `http.tls`, `http.tls_version` | code-proven; public blocked in this env (below) |
| 11 | JARM-equivalent | existing `tls_depth::jarm_equivalent`, `--jarm` | `http.jarm` | existing proof |
| 12 | DNS records dnsx-style | `suite::dns_suite` A/AAAA/CNAME/MX/TXT/NS/SOA/SRV/CAA (NS/SOA/SRV/CAA parsers added to `dns.rs`) | `dns.records` | live loopback fake resolver |
| 13 | Wildcard detection | random-label probe in `dns_suite` | `dns.wildcard` | live loopback |
| 14 | Subdomain passive | crt.sh CT live query + `parse_crtsh_names`; key-gated sources listed, not faked | `subdomains`, `passive_sources` | parser fixture; live needs network+authorization |
| 15 | Subdomain wordlist | `suite::subdomain_wordlist`, wildcard-filtered, cap 256 | `subdomains` | authorized-only gate tested |
| 16 | Safe template checks nuclei-style | `suite::builtin_templates` (8), matchers/extractors, GET-only validation | `templates` | live loopback (.git/HEAD, robots, headers) |
| 17 | Timing templates | `suite::timing_template` T0 paranoid..T5 insane | `timing` | unit |
| 18 | Rate/concurrency | timing -> `PortScanOptions` (cap 32 threads) | `timing` | unit + live |
| 19 | Adaptive RTT | `suite::AdaptiveRtt` Jacobson/Karels | `adaptive_rtt` | unit |
| 20 | JSON single schema | `SuiteReport::to_json`, schema `unified-scanner-suite/1` | CLI/MCP/web | live |
| 21 | Monitor timeline | `timeline[]` phase events with elapsed ms | `timeline` | live loopback |
| 22 | IANA IP protocols 0-255 | `registry::ip_protocol/all_ip_protocols` | `scanner registry`, `registry_coverage` | unit (counts sum 256) |
| 23 | IANA service registry | `registry::SERVICES` 425 entries + range labels | `scanner registry` | unit |
| 24 | Options inventory (many options) | `suite::options_inventory` (22 options) | `scanner options`, web checks JSON | unit JSON |
| 25 | Specialist agent scenarios | `suite::agent_tool_scenarios` (5 scenarios, gates, forbidden) | `scanner options`, web checks JSON | unit JSON |
| 26 | CLI wiring | `unified scanner suite|registry|options` (wave10) | CLI | compile + tests below |
| 27 | MCP wiring | `scanner_scan {suite,authorized,templates,timing,udp_ports}` | MCP | compile |
| 28 | Web wiring | `/api/v1/scanner/checks` gains suite schema/registry/options/scenarios | web API JSON | compile |

Safety gates: one named target, target policy checked before
traffic (library default loopback-only; CLI default named-host for
the explicitly named host), templates/subdomains require
`--authorized`, template validation rejects non-GET and
injection/traversal paths, credential header values redacted,
bounded ports (TCP 1024, UDP 256, words 256), concurrency cap 32.

## Proof

- `cargo test -j2 -p unified-scanner --lib`: **126 passed, 0
  failed, 1 ignored** (pre-existing live-network watch proof).
  New: 6 suite tests + 1 registry test.
- Live loopback multi-protocol (`examples/wave19_suite_loopback.rs`,
  exit 0, JSON): HTTP+SSH+SMTP TCP open, UDP echo open, discovery
  up, title/tech/favicon/body-hash, templates matched
  (.git/HEAD, security-headers, server-disclosure, robots), OS
  heuristic Linux (Ubuntu) from banners, DNS suite A=127.0.0.1
  from fake resolver with wildcard=false, timeline 8 phases,
  registry coverage as above. `all_ok: true`.
- Public gentle attempt (`--public`, example.com, T2, 80/443,
  UDP 53): **environment-blocked, not a real example.com proof.**
  This sandbox proxies/blocks direct public traffic: resolution
  returned a proxy address (198.18.118.44), TCP banners were the
  Muse connection-block message, HTTPS probe failed, DNS to
  1.1.1.1 returned rcode 5 (refused). Reported honestly; rerun on
  Ali's machine/network for the real public proof.
- Unified crate compile/tests: see lane report.

Honest limits: raw SYN/ICMP/SCTP/DCCP and TTL/window OS signals
need privilege + raw sockets (labelled, not faked); service
snapshot is curated-major, not the full IANA file; specific-probe
coverage 28.5%, generic 100%; crt.sh passive and real public
scanning unproven in this environment; template set is 8 safe
checks, not a nuclei-scale library (by design: no exploit,
injection, brute-force, or bypass templates).
