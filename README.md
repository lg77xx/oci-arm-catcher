# oci-free-catcher

[![CI](https://img.shields.io/github/actions/workflow/status/lg77xx/oci-free-catcher/ci.yml?branch=main&logo=github&label=CI)](https://github.com/lg77xx/oci-free-catcher/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Stars](https://img.shields.io/github/stars/lg77xx/oci-free-catcher?style=flat&logo=github&label=Star)](https://github.com/lg77xx/oci-free-catcher/stargazers)

**Grab Oracle Cloud's free Always Free capacity the moment it appears.** A single,
dependency-free binary that retries `LaunchInstance` for an Always Free shape
(`VM.Standard.A1.Flex` or `VM.Standard.E2.1.Micro`) until Oracle finally has
capacity — then launches your instance and pings you.

Forked from [deeplabua/oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher)
(MIT licence, original copyright retained). This fork adds support for fixed
shapes (`VM.Standard.E2.1.Micro`) alongside the original A1.Flex target, plus a
simple webhook notification on success/stop (Feishu/Lark or any JSON endpoint),
and keeps the binary name `oci-arm-catcher` for compatibility.

Caught your instance? [oci-free-keeper](https://github.com/deeplabua/oci-free-keeper)
tells you how close it is to being reclaimed as idle, and
[oci-free-audit](https://github.com/deeplabua/oci-free-audit) checks that it — and the rest of your
tenancy — stays free.

![oci-arm-catcher in action: two "Out of host capacity" answers, then the instance is created](assets/demo.gif)

<sub>Recorded against a local mock of the OCI API (`assets/demo/`) with a 5-second interval; the real default is 5 minutes.</sub>

If you've ever tried to create a free Ampere A1 instance and hit this,
repeatedly, for days:

```
ServiceError:
  code: InternalError
  message: Out of host capacity.
```

…this is for you. Start it, walk away, get a notification when your instance is
up.

> Works on **macOS, Linux, and Windows**. One binary that talks to the OCI API
> directly. Looking for the original bash / PowerShell scripts? They're in
> [`legacy/`](legacy/).

---

## Why this exists

Oracle's [Always Free tier](https://docs.oracle.com/en-us/iaas/Content/FreeTier/freetier_topic-Always_Free_Resources.htm)
gives every account **2 ARM OCPUs and 12 GB of RAM** on the Ampere A1 platform —
genuinely free, forever, no trial clock. Still one of the best free compute deals
anywhere: enough for a self-hosted app stack, a game server, or a personal VPN.

> **Note (June 2026):** Oracle quietly halved the Always Free Ampere allowance
> from 4 OCPU / 24 GB to **2 OCPU / 12 GB** (1,500 OCPU-hours + 9,000 GB-hours per
> month) on 15 June 2026, with no announcement. Pay-as-you-go accounts have
> reportedly kept the old 4 OCPU / 24 GB at no charge. One data point we checked
> ourselves: a PAYG tenancy created on 4 June 2026 runs a 4 OCPU / 24 GB A1 instance,
> and Oracle's Usage API shows it at **0.00 for September, October and November 2026**.
> Oracle hasn't confirmed this publicly, and newer tenancies may differ — check your
> own billing (Billing → Cost Analysis) before assuming. Set `OCPUS` / `MEMORY_GB` in
> your `.env` to whatever your account actually allows.

The catch: those ARM hosts are in heavy demand, so launching an instance very
often fails with **"Out of host capacity"**. US regions can be dry for hours or
days; even busy EU/APAC regions dip in and out. Capacity frees up
unpredictably, in small windows, and whoever's polling at that second wins.

`oci-arm-catcher` is that poller. It hammers the launch API on a polite interval,
recognises the "no capacity, try again" family of errors, and grabs the slot the
instant one opens — including rotating across multiple Availability Domains if
your region has them.

It's a single binary with no runtime dependencies — it signs OCI API requests
itself with the key in your `~/.oci/config`, so there's no OCI CLI or Python to
install. The original scripts have caught a 4 OCPU / 24 GB A1 instance on a
real account (under the pre-June-2026 limits).

## Who it's for

Anyone trying to provision an Always Free (or paid) `A1.Flex` ARM instance who
keeps hitting capacity errors — homelabbers, self-hosters, indie devs, students,
and devops folks who want a free always-on ARM box.

---

## How it works

```
loop:
  LaunchInstance  shape=<SHAPE> (shapeConfig only for Flex shapes) ...
  ├─ success              → print instance OCID + console link, notify, exit 0
  ├─ 4xx (request is bad) → print it, notify, stop (so you can fix config)
  │   auth failure / bad OCID / LimitExceeded
  └─ everything else      → wait RETRY_INTERVAL, rotate AD, retry
      "Out of host capacity" / 429 TooManyRequests / 5xx / timeout / network blip
```

`notify` = desktop notification (best effort) **and**, if `NOTIFY_URL` is set, a
webhook POST (Feishu/Lark body for Feishu URLs, otherwise `{"title","text"}`) so
you can get pinged on your phone when it lands or gives up.

The error handling is the important part: it stops immediately on real problems
(bad OCID, auth failure, quota exceeded) instead of looping forever against a
wall, and keeps retrying on everything else, so an unfamiliar transient error
can't silently end a multi-day hunt.

After a network error the binary resends the *same* request with the same
`opc-retry-token`, so if the launch actually went through and only the answer
was lost, OCI hands back that instance instead of creating a second one.

---

## Install

One self-contained binary. It talks to the OCI API directly — **no OCI CLI and no
Python needed**.

**Linux (aarch64, static musl — works on Oracle A1 Ubuntu)** — grab from this fork's Releases:

```bash
TAG=v0.2.0
curl -L -o oci-arm-catcher.tar.gz \
  "https://github.com/lg77xx/oci-free-catcher/releases/download/${TAG}/oci-arm-catcher-${TAG}-aarch64-unknown-linux-musl.tar.gz"
tar xzf oci-arm-catcher.tar.gz
cd "oci-arm-catcher-${TAG}-aarch64-unknown-linux-musl"
chmod +x oci-arm-catcher
```

Or pick a build from [Releases](https://github.com/lg77xx/oci-free-catcher/releases).

Other platforms: build from source with `cargo build --release` (Rust 1.92+). The
upstream builds at [deeplabua/oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher/releases)
do **not** include this fork's additions (E2.1.Micro, `COUNT`, webhook notifications).

## Prerequisites

1. **An Oracle Cloud account** (Always Free is fine). Note your **home region**
   — the one picked at sign-up. Always Free instances can **only** be created
   there.
2. **A VCN with a public subnet** in your home region. The OCI console's "Create
   VCN with Internet Connectivity" wizard sets this up in one click.
3. **An API key in `~/.oci/config`.** In the console: profile menu → *My
   profile* → *API keys* → *Add API key* → *Generate API key pair*. Download
   the private key, then paste the "Configuration file preview" it shows into
   `~/.oci/config` and point `key_file` at the downloaded key. (If you already
   ran `oci setup config`, you're done.) `region` there must be your home
   region.

Check it works — this is read-only, and it warns if `region` isn't your home
region:

```bash
oci-arm-catcher check
```

---

## Quick start

![oci-arm-catcher discover printing ready-to-paste .env lines](assets/discover.gif)

Write your OCIDs into `.env` (read-only — it launches nothing):

```bash
oci-arm-catcher discover > .env
```

Review `.env` (pick a subnet if you have several), then start the hunt:

```bash
oci-arm-catcher
```

That's it. It retries until capacity appears, launches the instance, prints its
console link and sends a desktop notification. `oci-arm-catcher --help` lists
every flag; each one can also be set in `.env` or as an environment variable.

Prefer the original bash / PowerShell scripts (OCI CLI + Python)? See
[`legacy/README.md`](legacy/README.md).

---

## Configuration

All settings live in `.env` (see [`.env.example`](.env.example)), or can be
passed as flags. Precedence: flag > environment variable > `.env`.

### Auto-discover your OCIDs

```bash
oci-arm-catcher discover
# or for E2 micro (x86):
# oci-arm-catcher discover --shape VM.Standard.E2.1.Micro
```

It's **read-only** — it launches nothing, just prints your compartment,
availability domain(s), public subnets and the latest matching image, formatted as
`.env` lines. Defaults to A1.Flex; use `--shape VM.Standard.E2.1.Micro` for x86
micro (and remember E2 is limited to one AD in multi-AD regions).

### Finding values manually

If you'd rather look them up in the console: **compartment** — the tenancy OCID
(profile menu → *Tenancy*); **availability domain** — *Compute → Instances →
Create instance → Placement*; **subnet** — *Networking → Virtual cloud networks
→ your VCN → Subnets*; **image** — an **aarch64** image from *Compute → Custom
images / Platform images*; **SSH key** — your `~/.ssh/*.pub`.

### All settings

Each setting can be a flag (`--retry-interval 120`), an environment variable or
a line in `.env`.

| Variable | Required | Default | Notes |
|---|---|---|---|
| `SHAPE` | no | `VM.Standard.A1.Flex` | Target shape. Use `VM.Standard.E2.1.Micro` for x86 micro (fixed 1/8 OCPU, 1 GB). |
| `COMPARTMENT_ID` | yes | — | Compartment / tenancy OCID |
| `AVAILABILITY_DOMAIN` | yes\* | — | Single AD |
| `AVAILABILITY_DOMAINS` | yes\* | — | Comma-separated ADs to rotate across; overrides the single one. Do **not** use for E2.1.Micro in multi-AD regions (E2 is limited to one AD). |
| `SUBNET_ID` | yes | — | Public subnet OCID |
| `IMAGE_ID` | yes | — | Image OCID matching shape architecture (x86_64 for E2.1.Micro, aarch64 for A1.Flex) |
| `SSH_KEY_FILE` | yes | — | Path to your `.pub` key |
| `OCPUS` | Flex only | — | A1.Flex only. Always Free max is 2 total (was 4 before 15 Jun 2026) |
| `MEMORY_GB` | Flex only | — | A1.Flex only. Always Free max is 12 total (was 24 before 15 Jun 2026) |
| `DISPLAY_NAME` | no | `arm-free-1` / `e2-micro-1` | Instance name in the console |
| `RETRY_INTERVAL` | no | `300` | Seconds between attempts |
| `BOOT_VOLUME_GB` | no | 50 (Oracle's default) | Boot volume size; the 200 GB Always Free block storage is shared by all boot and block volumes |
| `MAX_ATTEMPTS` | no | unlimited | Give up after this many attempts |
| `COUNT` | no | `1` | How many instances to end up with. Extra ones get `-2`, `-3`… appended to `DISPLAY_NAME`. The free allowance is a total you can split: E2.1.Micro `COUNT=2`; A1.Flex either `COUNT=1` with `OCPUS=2`/`MEMORY_GB=12`, or `COUNT=2` with `OCPUS=1`/`MEMORY_GB=6`. |
| `NOTIFY_URL` | no | — | Webhook POSTed when the hunt ends. Feishu/Lark bot URLs get Feishu's body shape; anything else gets `{"title","text"}` (ntfy, Bark, Slack, self-hosted). Also read as `NOTIFY_WEBHOOK`. Secrets in the URL are redacted from errors. |

Credentials come from `~/.oci/config` (`--oci-config`, `--profile` to change).

\* Set **either** `AVAILABILITY_DOMAIN` (one AD) **or** `AVAILABILITY_DOMAINS`
(rotation). If both are set, the rotating list wins. For fixed shapes
(E2.1.Micro) rotation is disabled: they are limited to one AD, so pass a
single `AVAILABILITY_DOMAIN` (the one marked "Always Free Eligible" in the
OCI console).

> **Which AD for E2.1.Micro?** Don't guess — a wrong AD looks like endless
> `Out of host capacity`. Ask Gemini/Claude: *"Which availability domain is
> Always Free Eligible for VM.Standard.E2.1.Micro in `<your-region>`?"* Or check
> the OCI console (create-instance page → Placement shows the eligible AD).
> You can also list AD names (the 4-char prefix is tenant-specific):
>
> ```bash
> oci iam availability-domain list --region <your-region> --all
> ```
>
> Examples (single-AD regions — only AD-1 exists):
> - US West (San Jose) `us-sanjose-1` → `<prefix>:US-SANJOSE-1-AD-1` (e.g. `Uocm:US-SANJOSE-1-AD-1`)
> - South Korea North (Chuncheon) `ap-chuncheon-1` → `<prefix>:AP-CHUNCHEON-1-AD-1`
>
> Multi-AD regions (Ashburn/Phoenix/Frankfurt etc.) have 3 ADs, but E2.1.Micro
> is typically eligible in only one of them — confirm the "Always Free Eligible"
> one before running.

### More than one instance

Always Free gives you a **total**, not a single instance, and `COUNT` lets you take
it in pieces. The hunt keeps going after the first success, names the next one
`<DISPLAY_NAME>-2` (then `-3`, …), and waits the full `RETRY_INTERVAL` before asking
again — a win never makes it hammer. If OCI answers `LimitExceeded` *after* at least
one instance exists, that is a normal finish (you have everything your quota allows),
not an error.

| Shape | Settings | Result |
|---|---|---|
| `VM.Standard.E2.1.Micro` | `COUNT=2` | both free micro instances |
| `VM.Standard.A1.Flex` | `COUNT=1`, `OCPUS=2`, `MEMORY_GB=12` | one full-size ARM box |
| `VM.Standard.A1.Flex` | `COUNT=2`, `OCPUS=1`, `MEMORY_GB=6` | two half-size ARM boxes |

Both E2 instances must sit in the same (single eligible) AD; A1 instances rotate ADs
as usual. One notification is sent at the end listing every instance.

### Multi-AD rotation

Regions like Ashburn, Phoenix, and Frankfurt have three Availability Domains,
and capacity can appear in any one of them. Set them all and the catcher cycles
through on each retry, multiplying your chances:

```bash
AVAILABILITY_DOMAINS="Abcd:US-ASHBURN-1-AD-1,Abcd:US-ASHBURN-1-AD-2,Abcd:US-ASHBURN-1-AD-3"
```

(Most single-AD regions just use `AVAILABILITY_DOMAIN`.)

---

## Keeping your instance

After a long hunt, the instance is worth protecting. These are the ways people lose one:

1. **Idle reclamation.** Oracle [may reclaim](https://docs.oracle.com/en-us/iaas/Content/FreeTier/freetier_topic-Always_Free_Resources.htm)
   an Always Free instance it considers idle: over 7 days, CPU (95th percentile), network
   **and** memory utilisation all below 20% (memory counts for A1 only). One metric above 20%
   is enough to stay safe — put the server to real use.
   [oci-free-keeper](https://github.com/deeplabua/oci-free-keeper) reads 7 days of your
   instance's metrics and shows which one keeps it safe, or that none does. The rule is written for Always Free
   accounts: on the PAYG tenancy above, an A1 instance "idle" by that definition since June 2026
   has not been reclaimed — a single observation, not a promise.
2. **The free trial ends.** Anything created during the 30-day trial that is *not* Always Free
   eligible — a bigger shape, A1 beyond the free allowance, extra storage — is stopped when the
   trial ends and deleted later, unless you upgrade to Pay-As-You-Go. Make sure the instance
   fits the Always Free limits below before the trial runs out.
3. **Limits change.** On 15 June 2026 the A1 allowance was halved without notice. On a PAYG
   account an instance above the allowance is not deleted, it starts costing money.
4. **Payment or terms problems.** On PAYG, a failed card payment can get the account suspended;
   any account can be terminated for breaking Oracle's terms (crypto mining is the classic).
5. **Your own mistake.** Terminating an instance deletes its boot volume unless you choose to
   keep it.

What helps:

- **Back up the boot volume.** Always Free includes 5 volume backups (boot and block together).
  A backup survives whatever happens to the instance; you can create a new one from it — and
  catch capacity for it with this tool again.
- **Is it idle?** Run [oci-free-keeper](https://github.com/deeplabua/oci-free-keeper): read-only,
  one line per instance — Safe, Close or At risk against Oracle's idle rule. Exit code 2 means
  at risk, so it fits in a daily cron job.
- **Is it still free?** Run [oci-free-audit](https://github.com/deeplabua/oci-free-audit): a
  read-only check of your tenancy against the Always Free limits and against what Oracle
  actually billed — A1 size, paid shapes, storage, backups, a budget alert. Exit code 0 means
  all free, so it fits in cron.
- **Set a budget alert** (Billing → Budgets, e.g. 1.00 with an email at 100% actual) so a charge
  reaches you the day it starts, not at the end of the month.

The full Always Free compute allowance, for reference: **A1.Flex — 2 OCPU and
12 GB in total** (one instance, or two smaller ones), plus up to two
**E2.1.Micro** (1/8 OCPU, 1 GB) instances, and **200 GB** of block storage
shared by all boot and block volumes. All in your home region.

---

## Running it in the background

You'll likely want this running for hours. Pick one:

**tmux / screen** — a session you can detach from and come back to:

```bash
tmux new -s catcher
```

Inside the session:

```bash
oci-arm-catcher
```

Detach with `Ctrl-b` then `d`; come back with:

```bash
tmux attach -t catcher
```

### Getting told when it lands

Add a webhook and the hunt pings you on success *and* on giving up — no need to
keep a terminal open:

```bash
NOTIFY_URL="https://open.feishu.cn/open-apis/bot/v2/hook/xxxx"
```

| Service | URL |
|---|---|
| Feishu / Lark bot | `https://open.feishu.cn/open-apis/bot/v2/hook/...` |
| ntfy | `https://ntfy.sh/your-topic` |
| Bark | `https://api.day.app/your-key` |
| Telegram | `https://api.telegram.org/bot<token>/sendMessage?chat_id=<id>` (see note) |
| Self-hosted | any `https://` endpoint that accepts JSON |

Feishu is recognized by its URL and gets the exact body a custom bot expects
(`msg_type`/`content`), including the non-zero `code` it returns when it rejects
you. Everything else receives `{"title": "...", "text": "..."}`. A failing
webhook prints a warning and never fails the hunt.

> Telegram needs `chat_id` and its body shape differs; use a relay or ntfy
> instead, or open an issue.

**nohup** — fire and forget, logs to a file:

```bash
nohup oci-arm-catcher > catcher.log 2>&1 &
```

Follow the log:

```bash
tail -f catcher.log
```

**Windows** — leave a PowerShell window open, or start it in the background:

```powershell
Start-Process oci-arm-catcher -RedirectStandardOutput catcher.log -WindowStyle Hidden
```

In a terminal you get a live countdown; in a log file, one line per attempt.

---

## Troubleshooting

**`oci-arm-catcher check` fails with `NotAuthenticated` (401)**
The key or fingerprint in `~/.oci/config` doesn't match the API key uploaded in
the console, or `key_file` points at the wrong file. OCI also answers 401 when
`region` is one your tenancy isn't subscribed to — set it to your home region. Encrypted keys aren't
supported yet — write an unencrypted copy with
`openssl rsa -in key.pem -out key_nopass.pem` and point `key_file` at it.

**It keeps printing `InternalError: Out of host capacity.`**
That's expected — it's working. Capacity genuinely isn't available yet. Leave it
running. Consider adding more Availability Domains.

**`NotAuthorizedOrNotFound` and it stops immediately**
This is *not* a capacity error, so the catcher stops on purpose. Usually a wrong
or mismatched OCID — check that `COMPARTMENT_ID`, `SUBNET_ID` and `IMAGE_ID`
all belong to the **same region** as your profile.

**`LimitExceeded`**
You've hit the free-tier allowance for that shape. For A1.Flex: **2 OCPU / 12 GB
total** (since 15 Jun 2026). For E2.1.Micro: **2 instances**. Delete/shrink
existing instances or lower `OCPUS` / `MEMORY_GB` (A1 only). Not a capacity error,
so the catcher stops.

**The image won't boot / wrong architecture**
`IMAGE_ID` must match the shape: **x86_64** for `VM.Standard.E2.1.Micro`,
**aarch64 (ARM)** for `VM.Standard.A1.Flex`. Use `discover --shape <SHAPE>`.

**Notifications don't show up**
They're best-effort; the terminal output is always there. On Linux they need a
running notification daemon (any desktop environment has one).

---

## Development & tests

The Rust workspace has two crates: `crates/core` (`oci-arm-catcher-core` — the
Compute/Identity calls and the retry loop) and `crates/cli` (the `oci-arm-catcher`
binary). Reading `~/.oci/config`, request signing and the HTTP client live in
[oci-request-signer](https://github.com/deeplabua/oci-request-signer)
([crates.io](https://crates.io/crates/oci-request-signer)), shared with the other
OCI tools by the original author. `OCI_ARM_CATCHER_ENDPOINT=http://127.0.0.1:8799` points the binary
at a local mock (`assets/demo/mock-oci.py`) instead of Oracle.

```bash
cargo test
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo fmt --all
```

A read-only call against your own account:

```bash
cargo run -- check
```

The README GIFs are recorded with [VHS](https://github.com/charmbracelet/vhs)
against a local mock of the OCI API: `vhs assets/demo/demo.tape`. Tests for the
legacy scripts are described in [`legacy/README.md`](legacy/README.md#tests).

---

## Disclaimer

This tool only calls the official OCI API with your own key, on a polite retry
interval — it doesn't bypass any limits or do anything Oracle's own console
doesn't. You're responsible for staying within your account's terms and free-tier
limits. Provided as-is under the MIT License.

## Contributing

Issues and PRs welcome — especially: more OS/notification backends, smarter
backoff, and region/AD presets.

For the original A1-only version, see upstream
[deeplabua/oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher).

## Support

If this caught you a free server:

- ⭐ **[Star the repo](https://github.com/lg77xx/oci-free-catcher)** — it helps other people fighting "Out of host capacity" find it.
- ☕ Consider supporting the original author at [deeplab.tools](https://deeplab.tools).

Both are completely optional. The tool is free and always will be.

## License

[MIT](LICENSE)
