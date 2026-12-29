# Network Boundary

KnegisWhisper is local-first. It has no hosted backend, no account, no license check, no
telemetry, and no vendor API key. **Apart from the once-a-day update check, on by default
with a switch in Settings > Diagnostics,
nothing is sent anywhere unless the user configured it or asked for it.**

## The rule

Every outbound request must declare exactly one purpose. There is no default and no unlabelled
path.

| Purpose | Example |
| --- | --- |
| `user-configured-ai-provider` | A reasoning call to the provider whose key the user entered. |
| `user-configured-transcription-provider` | A transcription call to a user-configured endpoint. |
| `user-configured-calendar-provider` | Google Calendar or Outlook, with the user's OAuth grant issued to the app-owned client or an Advanced custom client. |
| `user-triggered-model-download` | Fetching a GGUF or GGML the user chose to install. |
| `user-triggered-media-import` | yt-dlp fetching a URL the user pasted. **No live caller** — see "SSRF guards for URL import". |
| `own-github-releases-updater` | Update check against this project's own releases, automatic by default or manual. |
| `explicitly-configured-self-hosted-endpoint` | A self-hosted transcription or inference server the user pointed us at. |

The list is mirrored in `config/forbidden-domains.json` under `allowedEgressPurposes` and in the
`RequestPurpose` enum in `crates/network-policy`.

## How it is enforced

`crates/network-policy` builds the application's outbound
`reqwest::Client`, and constructing a request through it requires a `RequestPurpose`. A call
site that cannot name its purpose does not compile.

Building a client anywhere else is a Clippy error. `clippy.toml` lists `reqwest::Client::new`,
`reqwest::Client::builder`, `reqwest::ClientBuilder::new` and `reqwest::get` under
`disallowed-methods`, and CI runs Clippy with `-D warnings`. Other crates still depend on
`reqwest`, because `NetworkPolicy` hands back a `reqwest::RequestBuilder` and callers name
reqwest's form, header and response types. Depending on it is allowed; building a client is not.

The exceptions carry `#[allow(clippy::disallowed_methods)]` and a comment:

* `kw_local_api::transport::client`, used by the CLI, the MCP server and tests to reach this
  machine's own local API. It is HTTPS-only, trusts only the certificate the desktop published
  for the session, ignores proxies and follows no redirects.
* Test clients pointed at loopback stubs, in `network-policy`, `calendar-core`'s OAuth flow test,
  `provider-probe` and the desktop's calendar tests.

Clippy cannot name the implementation of the `Default` trait here. The
[network contract](../tools/command-audit/network.mjs) checks explicit
`Client::default` and `ClientBuilder::default` uses outside `crates/network-policy`,
including file-local aliases and qualified calls. Run it with
`node tools/command-audit/network.mjs` or `node tools/release/contracts.mjs`.
This source scan cannot resolve every inferred type, macro expansion or cross-file
alias. It treats an unrelated type named `Client` conservatively. Use a distinct
name in that case.

**The frontend gets no network capability at all.** No `http:` permission in any Tauri
capability file, and a strict CSP. React components cannot make outbound requests; they ask Rust,
which decides. This is a deliberate inversion of Pluely, which ships `"csp": null` and a
capability granting `http:default` over `http://**` and `https://**`.

**Startup requests.** There are two exceptions to launching without network I/O: a summary
still queued when the app last closed, sent to the provider the person chose for summaries,
and the once-a-day update check. The summary worker claims queued jobs when it starts;
only in-flight jobs are marked interrupted (`summaries::start`, read from code under KNEG-343).
"Check for updates automatically" on Settings > Diagnostics is on by default.
The app checks whether it is due 15 seconds after launch and then once an hour. That decision
reads local settings and sends nothing; only a due automatic check sends a request.
With the switch off, only "Check for updates" sends that request. The update check is never
a condition of starting. Nothing else is sent just because the app started or gained focus.
The hourly due evaluation sends nothing; a due automatic update check sends at most daily.

**No hidden fallback.** If a provider fails, the operation fails. Nothing is silently retried
against a different provider, and no local failure escalates to a remote service. Ambiguous
provider dispatch is an error, not a guess (see `PORTING_MATRIX.md`).

## The scanner

`config/forbidden-domains.json` drives a scanner that fails the build if a forbidden host or
identifier appears outside an allowlisted path.

**Scanned:** Rust, TypeScript, JavaScript, `tauri.conf.json`, capability files, `Cargo.toml`,
`package.json`, `.env.example`, `config/`, sidecar definitions, **built frontend assets**, and
**`.github/workflows/`**.

Those last two are in scope because of a real defect found in the upstream audit: OpenWhispr's
CI workflows still default `VITE_AUTH_URL` to `https://auth.openwhispr.com`, and the main
process's `getAuthUrl()` has no guard against it. A `src/`-only scan sees nothing; a CI-built
binary carries the vendor host. **The scanner ships with a negative test asserting it catches
exactly that pattern**, so we know it is looking where it claims to.

The scanner also blocks two build-time couplings that no host blocklist would catch:
`OpenWhispr/whisper.cpp` and `OpenWhispr/openwhispr/releases`. Depending on a vendor's GitHub
org for binaries is a vendor dependency even though no vendor domain appears in the code.

**Allowlisted paths:** `docs/**`, `NOTICE`, `LICENSE*`, the three `config/*.json` files that must
name vendor services in order to declare them removed, and test fixtures. Documenting what was
removed is not the same as depending on it.

## Third-party hosts we do talk to

Only for the purposes above. The update check sends no credentials; provider requests use the
user's own credentials. Grouped as the audit found them:

**Inference and transcription** — `api.openai.com`, `api.anthropic.com`,
`generativelanguage.googleapis.com`, `api.groq.com`, `api.berget.ai`, `openrouter.ai`,
`api.x.ai`, `api.mistral.ai`, `streaming.assemblyai.com`, `api.deepgram.com`, Azure OpenAI deployments,
AWS Bedrock, and Google Vertex AI.

Corti Models sends its regional API key to `ai.eu.corti.app` or `ai.us.corti.app`.
The user-triggered Corti Speech sign-in check sends OAuth credentials to
`auth.{eu,us,fr}.corti.app` in the credential's region and tenant realm. File and meeting
transcription stop before sending audio to Corti. Tinfoil operations requiring attestation
stop before sending credentials or content.

**Model and binary downloads** — `huggingface.co`, `github.com` release assets.

**Update check** — `GET https://api.github.com/repos/Knegis/KnegisWhisper/releases?per_page=30`,
through `NetworkPolicy` under `own-github-releases-updater`
(`apps/desktop/src-tauri/src/updater.rs`). It sends no credentials. GitHub learns the network
address and the app version in `User-Agent: KnegisWhisper/<version>`; nothing else is sent.
It runs when someone presses "Check for updates", or at most once a day automatically.
"Check for updates automatically" on Settings > Diagnostics is on by default
(`updates.automatic`). The app decides whether a check is due 15 seconds after launch
and then once an hour.
The decision reads `updates.automatic` and `updates.lastAutomaticCheck` locally. A missing,
future, or at least 24-hour-old attempt is due. The attempt time must be saved before the request;
if saving fails, nothing is sent. With the switch off, only the button sends a request.
The check needs a public repository, which this is (checked 16 November 2026). A private,
renamed or removed repository makes every check report "No public release could be found".
The check downloads and installs nothing.

**Calendars** — `accounts.google.com`, `oauth2.googleapis.com`, `www.googleapis.com`,
`login.microsoftonline.com`, `graph.microsoft.com`. Google uses the authorization and token
endpoints plus `www.googleapis.com` Calendar v3 `users/me/calendarList` and
`calendars/{id}/events`. Outlook uses Microsoft authorization/token endpoints and Graph
**v1.0** `me/calendars` and `me/calendars/{id}/calendarView`, with
`Prefer: outlook.timezone="UTC"`. These use only
`RequestPurpose::UserConfiguredCalendarProvider`; there is no new host or purpose.

Calendar requests happen on Connect, Sync now, or when Meetings opens (at most once per
5 minutes per provider for that automatic sync). They never run at launch, on focus or on a
timer. Event sync is a bounded snapshot of [now - 24 hours, now + 30 days), with UTC times
and declined events excluded. Each calendar commits atomically; a page failure keeps its cache.
The local Upcoming and meeting-candidate readers make no network requests; their Meetings UI
is built and fixture-tested, still unverified against real accounts.

**Media import** — nothing, currently. The entry point is closed; see "SSRF guards for URL
import" below.

## SSRF guards for URL import

**URL import is disabled, and this section is the reason.** `media_import_url` is not
registered as a Tauri command and `Notes > Upload` offers no URL field, so
`RequestPurpose::UserTriggeredMediaImport` has no live caller. `media:url-import` is
`reachable: false` in `config/integration-manifest.json`, carrying the same reason. The backend is
kept dormant rather than deleted — see the `URL IMPORT, DORMANT` section of
`apps/desktop/src-tauri/src/media.rs` — so that re-opening it is a decision about the fetch
boundary rather than a rewrite.

What follows is the accounting that closed it, and the bar re-opening has to clear.

**What this application can check.** Before a pasted URL is handed to anything that would fetch
it, `media::validate_import_url` checks it once — scheme, the vendor blocklist, and a **literal**
private-or-link-local host, exactly as `is_private_host` sees any other purpose's target — under
`RequestPurpose::UserTriggeredMediaImport`, and that is the only direct use the module makes of
`kw_network_policy`. The check makes no network request of its own and resolves no name.

**What it cannot check: the fetch.** Fetching the URL is the pinned `yt-dlp` sidecar's job,
running as a separate process with its own HTTP stack, its own DNS resolution, its own redirect
handling and its own per-site extraction logic — none of it observed, validated, or routed through
`kw_network_policy`. Bounding it was left to flags yt-dlp enforces on itself: a 500 MB
`--max-filesize` cap, a bounded `--socket-timeout`, playlist expansion off, and its own update and
config-file checks off. Those are best-effort limits on a process this application does not
otherwise control, not a claim that they close every avenue a general-purpose fetcher could be
pointed down.

Two gaps in particular. A hostname that resolves to a private address only at the moment yt-dlp
connects — DNS rebinding — is not caught by the literal-host check, because that check runs before
any resolution happens; see "What none of this stops: DNS rebinding" below, which states the same
limit for the crate's other entry points. And a redirect yt-dlp follows internally is not
re-validated the way `NetworkPolicy::download_to_file` re-validates every hop for the requests that
do go through it (sidecar and model downloads) — that mechanism is real and proven for its own
purposes, but yt-dlp's fetch does not run through it, so the proof does not extend to what yt-dlp
itself does with the URL.

**Re-opening it means every address yt-dlp resolves, every redirect it follows, and every request
its extractors generate can be checked against the policy** — not a stricter up-front check. The
up-front check was never the weak part.

An earlier version of this section described "DNS resolution followed by rejection of private and
link-local addresses", ported from `urlAudioDownloader.js`'s design and never true of this crate,
which resolves no names at all. Task 19 corrected it; the history is in
`docs/ENGINEERING_LOG.md`.

## The local API is inbound, and not egress either

`crates/local-api` *listens*; it does not send. It is in this document anyway
because it is the other half of the same boundary — the surface through which
this application's data can leave the process.

Three properties hold it:

- **Loopback only.** `serve` takes an already-bound listener and refuses one
  whose address is not a loopback address. There is no configuration option to
  widen it. Upstream binds `127.0.0.1` and then checks each request's remote
  address as a second line of defence; here a non-loopback listener never reaches
  the router, so a future edit that widens the bind fails at startup rather than
  quietly exposing everything.
- **Authenticated with a fresh token.** 256 bits from the operating system's
  randomness, per run, compared in constant time. Never derived from a machine
  identifier — that would be the device fingerprinting the brief forbids, and it
  would be guessable.
- **Discoverable only through a file whose permissions are read back.**
  `~/.knegiswhisper/local-api.json` is `0600` on Unix, verified rather than
  assumed. Windows has no `chmod`, so it reports what it actually has — the
  user's account and administrators, inherited from the profile directory —
  rather than claiming owner-only.

An unauthenticated request gets `401` whatever the path, including paths that do
not exist, so the surface cannot be mapped by anyone who can reach the port.

## Loopback is not egress

Talking to a sidecar this application started — `whisper-server`, and later `llama-server` — is
not one of the seven purposes, because nothing leaves the machine. `NetworkPolicy::loopback`
takes a **port and a path, never a URL**, and builds the address itself. There is no parameter
that could aim it at another host and no way for a later change to widen it quietly, which is
what makes "not egress" a property of the signature rather than a claim in a comment. The path is
parsed rather than trusted, so one carrying a scheme or an authority is refused.

Each sidecar server is bound to `127.0.0.1` by its own command line: `whisper-server` and
`llama-server` are passed `--host 127.0.0.1`, and `sherpa-onnx-online-websocket-server`
`--host=127.0.0.1`. `kw_sidecar::port` only chooses the port, by probing a loopback bind, and
takes no address either.

Before an inference request or readiness handshake, the managed client connects and asks the
kernel which process owns the server end of that exact TCP connection. The launcher captures
the engine identity at startup. Whisper, Llama and Sherpa write only to the verified socket.
A cached port or a process that has already exited cannot authorize a subsequent request.

`whisper-server` and the streaming server have no authentication; `whisper-server`'s `--help` lists
no key option. A bind to `0.0.0.0` would be an open transcription endpoint on the network, and any
process on this machine can reach them on loopback.

`llama-server` is the exception. Each start gets a new key in `LLAMA_API_KEY`, kept off the command
line so the process list doesn't show it, and `--no-slots` closes the slots monitor. Measured on
b9763 on 2026-11-02: chat and `/props` answer 401 without the key, `/slots` answers 401 without it
and 501 with it, and `/health` and `/v1/models` stay open, which reveals the model's name and is
what the readiness poll uses. The server logs the key's last 4 of 64 characters. It still reflects
any `Origin` in its CORS headers, so the key is what stops a web page calling the model. It does
not stop a process with debug rights under the same account, which can read the child's environment.

**That happened, and the streaming server is why the host has to be checked, not just passed.**
The pinned `sherpa-onnx-online-websocket-server`, v1.13.4, has no host option: its `--help` lists
`--port` and nothing to choose an address, and started without one it listened on `0.0.0.0`
(measured 2026-10-23 with `Get-NetTCPConnection`). So `sherpa_stream.rs` reads the executable's
`--help` before every start and refuses one that offers no host option
(`require_loopback_bind_support`, `5c8f6aa`). With v1.13.4 that refusal is expected every time, so
local-streaming meetings do not start. That is believed from the guard and the measured help text;
it was not run in the app. The guard reached `main` on 2026-09-05 and `dev` only on 2026-10-23.
Builds from `dev` in between, including the release build installed on 2026-09-19, started the
streaming server on every interface. A Windows Firewall inbound Allow rule for the executable,
from an earlier prompt, left nothing on the machine in its way. That exposure is KNEG-484.
Restoring local streaming with a server that can bind loopback is KNEG-485.

## Redirects are followed, one validated hop at a time

The client is built with `redirect::Policy::none()`, because a silently followed redirect is how
an allowed host becomes a disallowed one. But downloads genuinely need redirects: a GitHub
release asset answers with a 302 to a storage host, so refusing to follow means refusing to
download.

So they are followed *visibly*. Every hop is validated against the same purpose before it is
requested, the chain is bounded at five, and the hops taken are returned so a report can say
where the bytes actually came from rather than implying they came from the URL that was asked
for. A redirect to plaintext, to a blocked vendor host, to a private or link-local address (over
either scheme, since the fix described under "Plaintext HTTP, and HTTPS to a private address"),
or to a scheme the purpose does not allow is an error naming both ends.

Downloads have no total time limit. Each request, including each validated redirect, has two
minutes to connect, complete TLS and receive the response headers. A two-minute gap between body
chunks also ends the download. The operating system or peer can end the connection sooner.
Ordinary HTTP requests keep a ten-second connection timeout and a five-minute total timeout unless
the caller overrides the total. Both sets of clients share the same redirect and proxy rules and
route loopback directly.

## What `user-triggered-model-download` covers

Both the model and the runtime that executes it. Installing local transcription is one action
from the user's point of view, and it needs a `whisper-server` binary as well as a GGML model
file; splitting them would say the boundary is about file types rather than about reasons, and
the seven-purpose count is a stated constraint.

The executable half is more dangerous, and that is answered by a stronger requirement rather than
a separate purpose: `kw_sidecar::Asset` cannot be constructed without a pinned SHA-256, so a
binary only ever reaches this purpose when its exact bytes were decided at review time. A model is
held to a *weaker rule* — a digest where one is known, a size within a tolerance otherwise — and
which check applied is reported to the caller rather than implied, because wrong weights produce
bad transcripts while wrong code produces a compromised machine.

**As of 2026-08-31 every model this application can install is in fact digest-pinned** — all six
whisper models, both installable Parakeet archives, and all 39 local-LLM GGUF objects. So the
weaker rule is what the *type system* permits, not what the shipped registry contains. It stays
weaker on purpose: a whisper model added to the baseline before somebody spends the bandwidth
degrades to a size check rather than becoming uninstallable, which is the opposite of the sherpa
rule (`MissingPin`, refuse) and deliberate.

**Two digest standards, and the boundary is where the difference lives.** The whisper and Parakeet
pins are bytes this project downloaded and hashed. Thirty-two of the thirty-nine GGUF pins are
Hugging Face's stated `lfs.oid`, read from `/api/models/{repo}/tree/{commit}` — a true SHA-256 of the
object, because git-lfs is content-addressed on it, but *delivered by the same host that serves the
bytes*. It closes a corrupted transfer, a truncation that kept the length, and an accidental
re-upload. It does not close a compromised huggingface.co, and it is never reported as though it
did: `VerifiedBy::StatedDigest` is a distinct state on the wire and a distinct sentence on screen.
Seven of the thirty-nine were downloaded and hashed here, one per publishing organisation, which is
how the metadata itself was tested. See KNEG-45.

## Plaintext HTTP, and HTTPS to a private address

Only one purpose may reach a private, loopback or link-local host at all:
`explicitly-configured-self-hosted-endpoint`. Private means, for an IPv4 address: loopback, the
RFC 1918 ranges, link-local (`169.254.0.0/16`, which includes the `169.254.169.254` cloud-metadata
address with nothing metadata-specific required to catch it), `0.0.0.0/8` in full, and
`100.64.0.0/10` (the shared address space carrier-grade NAT uses, and a standard SSRF target). For
an IPv6 address: loopback (`::1`), unspecified (`::`), unique-local (`fc00::/7`), and link-local
(`fe80::/10`) — native IPv6 ranges, with no "mapped" IPv4 form, unlike the next case. And
separately: any of the IPv4 cases above **embedded in an IPv6 literal**, either as
`::ffff:a.b.c.d` (IPv4-mapped) or as `::a.b.c.d` (IPv4-compatible, deprecated but still decodable)
— `::ffff:127.0.0.1` and `::127.0.0.1` are both `127.0.0.1` wearing an IPv6 costume, and this
predicate looks through the costume rather than treating it as a separate, IPv6-native address.
`.local`, `.internal`, `.home.arpa`, and single-label hostnames count as private too, and a
trailing DNS-root dot (`localhost.`, `nas.local.`) is stripped before any of these checks run, so
it changes none of their answers. Everything else is not private, and no purpose other than the
self-hosted one gets the exemption at all. That purpose may reach a private host over plain HTTP
**or** over HTTPS; every other purpose is refused a private target under either scheme. Tests
assert all of the above, one case per form.

The exemption covers the whole private range rather than only loopback because a model server on
another machine on the user's own network is an ordinary setup, and refusing it would mean the
only way to use one is to put a certificate on it. That is a real trade — audio and any
configured credential cross the local network in the clear when the endpoint is plain HTTP — and
it belongs to the user, for an endpoint they typed in themselves. The same reasoning is why CGNAT
was added to the private set rather than left alone: the self-hosted purpose stays free to reach
one deliberately, so widening what every other purpose is refused costs nothing real. That
addition cuts both ways, deliberately: `100.64.0.0/10` and the rest of `0.0.0.0/8` are now also
private for the *plaintext* check, so `http://100.64.0.1/` and `http://0.1.2.3/`, previously
refused for every purpose including the self-hosted one, are now reachable in the clear by the
self-hosted purpose exactly as the rest of the private range already was.

**The purpose is a property of the destination, not the feature.** A self-hosted whisper server
is reached with `explicitly-configured-self-hosted-endpoint`, not
`user-configured-transcription-provider`, even though the request is a transcription. Getting
that backwards is not cosmetic: it was a real bug, caught by a test, in which a local whisper or
llama.cpp server could never be reached because the policy layer refused the scheme before
sending, and the error blamed the scheme rather than the configuration.

`is_private_host` lives in `crates/network-policy` and route resolution delegates to it, so the
security layer and the routing layer cannot disagree about what counts as private. They did
disagree once — route resolution accepted the private range while the policy layer accepted only
loopback — which meant an endpoint the settings screen accepted was refused at send time.

### Three corrections this document did not previously mention

**1. The HTTPS and WSS arms ran no host check at all.** Until this was fixed, `validate`'s
`https` arm ran no host check whatsoever, for any purpose: `https://127.0.0.1/`,
`https://169.254.169.254/` and `https://[::1]/` were all accepted for every one of the seven
purposes, and because redirects are re-validated through that same function (see below), a
redirect to one of those addresses was *followed*, not refused. A valid TLS certificate says
nothing about whether a host sits on the public internet or on loopback, and the code was
treating "https" as proof of the latter. `wss` had the identical gap in `validate_websocket`.
Both arms now run the same `is_private_host` check the `http`/`ws` arms already ran, gated by the
same one purpose. This closes the gap without widening or narrowing what a self-hosted endpoint
may do: it could already reach a private host in the clear, so allowing it to do the same over
TLS is not a new exposure, and every other purpose loses only a capability nothing legitimate was
using — every call site that reaches a private address at all already does so under
`explicitly-configured-self-hosted-endpoint`.

**2. `is_private_host` itself missed IPv4-embedded IPv6 and the trailing DNS-root dot.**
These are bugs in the predicate, independent of finding 1: `is_private_host` is also consulted by
the plaintext arms and by `transcription-core`'s route-resolution layer, so both misses were live
before the HTTPS/WSS fix, just reachable only through the plaintext exemption. `::ffff:127.0.0.1`
and `::127.0.0.1` read as ordinary, non-loopback, non-unique-local, non-link-local IPv6 addresses
under the old logic, because none of `is_loopback`, `is_unspecified`, or the unique-local/
link-local bitmasks look at an embedded IPv4 address. And a trailing dot — `localhost.` —
defeated every branch in the function simultaneously: not equal to `"localhost"`, not ending in
`.local`, not a valid IP literal, and still containing a `.` so the single-label fallback never
fired either. The same trailing-dot miss existed in the vendor blocklist check (`is_blocked`):
`openwhispr.com.` matched neither the exact-match nor the suffix-match branch, so it was not
blocked. Both are fixed by normalising the trailing dot away before any comparison runs.

**3. Before finding 1, a predicate miss meant fail-closed; after it, the same miss means
fail-open.** This is why 2 was worth fixing at all, and why any future gap in `is_private_host`
now matters more than it used to. Before the HTTPS/WSS fix, a false negative in `is_private_host`
meant a plaintext request to that address was refused (the plaintext arm only *allows* what the
predicate says is private, so a miss loses permission, not gains it). After the fix, the same
false negative means an HTTPS or WSS request to that address is *allowed*, because the private
check is what refuses it. `is_private_host` did not change what it was for; what changed is that
a gap in it now bypasses a control rather than only breaking a convenience.

**What none of this stops: DNS rebinding.** The check runs against the literal host in the URL at
validation time, before any connection is attempted. It has no view of DNS. A hostname that
resolves to a public address when validated and to `127.0.0.1` or a link-local address when
`reqwest` actually connects — "DNS rebinding" — passes this check and is not caught by anything
else in this crate. Closing that would need a check against the address actually dialled, at
connect time, which is a materially different and harder problem than the ones the corrections
above address, and is not implemented here.

### The IPv4-embedding family, closed as a family

Three narrower gaps were raised during the SSRF review and deliberately left as they were. Two of
them are closed as of 2026-08-31 (KNEG-93); the third is still a decision and is below.

**Why they were reopened.** Each had been accepted on the same reasoning — that the prefix is not
routed on an ordinary host, so a `connect()` to it fails rather than arriving. That is a claim about
the *host's* configuration, and it stops holding the moment a machine has 6to4 or a NAT64 resolver,
which is not something this process can see. The accepted-residue note itself said that if the
family were ever closed it should be closed **as a family**, by enumerating the RFCs rather than
adding a prefix each time somebody notices one. That is what `embedded_ipv4s` now does:

| form | prefix | RFC | was it handled before? |
| --- | --- | --- | --- |
| IPv4-mapped | `::ffff:0:0/96` | 4291 §2.5.5.2 | yes, by `to_ipv4` |
| IPv4-compatible (deprecated) | `::/96` | 4291 §2.5.5.1 | yes, by `to_ipv4` |
| IPv4-translated (SIIT) | `::ffff:0:0:0/96` | 2765 | **no** |
| NAT64, well-known prefix | `64:ff9b::/96` | 6052 §2.1 | **no** |
| NAT64, local-use prefix | `64:ff9b:1::/48` | 8215, laid out by 6052 §2.2 | **no** |
| 6to4 | `2002::/16` | 3056 | **no** |
| Teredo | `2001:0::/32` | 4380 | **no** |

In every one of these the embedded address is where the packet ends up: a dual-stack kernel delivers
an IPv4-mapped address directly, a NAT64 gateway translates and forwards, and a 6to4 or Teredo
tunnel encapsulates and sends to the embedded IPv4. So unwrapping and re-checking against the IPv4
rules is the only reading that describes where the bytes go.

Teredo is the one form carrying **two** addresses — the server in the clear at bits 32..64 and the
client at bits 96..128 XORed with all-ones — and either being private refuses the address, because a
packet to it involves both hosts.

Two layouts are easy to get wrong in a way that still parses, so the tests state the bits rather than
trusting the implementation to state them: the NAT64 `/48` address is split around a reserved octet
(sixteen bits at 48..64, sixteen more at 72..88), and Teredo's client half is obfuscated. Each layout
was also deliberately broken to confirm the tests catch it.

**What this still cannot enumerate.** RFC 6052 permits a *network-specific* NAT64 prefix of any value
at `/32`, `/40`, `/48`, `/56` or `/64`. Only the well-known and local-use prefixes have fixed values,
so a site running NAT64 on its own prefix is invisible here. Seeing it would mean reading the host's
resolver configuration — the same class of problem as DNS rebinding, and out of scope for the same
reason.

`blocked_hosts()` now strips trailing dots from the configured vendor hosts as well, matching what
`is_blocked` already did to its input. No entry in `config/forbidden-domains.json` has one, so that
closed a footgun for whoever next edits the file rather than a live hole.

### Still accepted: DNS rebinding

**Out of scope, deliberately.** The check runs against the literal host in the URL at validation
time and has no view of DNS, so a name that resolves to a public address when it is validated and a
private one when it is dialled defeats it. Closing that means checking the address actually
connected to, at connect time — materially harder, explicitly not attempted, and the same problem
that caused URL import to be withdrawn (KNEG-87).

## Self-hosted and no-auth endpoints

Users may configure endpoints requiring bearer tokens, Azure `api-key` headers, or no
authentication at all. A self-hosted route is emitted with `auth: { scheme: "none" }` and
`sizeCapBytes: null`, and it takes precedence over a stale local-transcription preference. It must
still pass endpoint validation — the check that a "custom" endpoint has not been left at the
default OpenAI base URL is load-bearing, because without it the user's key and audio would go to
OpenAI instead of their own server.
