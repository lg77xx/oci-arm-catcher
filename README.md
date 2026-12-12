# oci-free-catcher

[![CI](https://img.shields.io/github/actions/workflow/status/lg77xx/oci-free-catcher/ci.yml?branch=main&logo=github&label=CI)](https://github.com/lg77xx/oci-free-catcher/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Watches Oracle Cloud's free tier and grabs an instance the second capacity
appears — for the **A1.Flex (ARM)** and **E2.1.Micro (x86)** Always Free shapes.
One static binary, no OCI CLI, no Python. When it lands (or gives up) it pings
you on Feishu/Lark, ntfy, Bark, or any webhook.

Forked from [oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher)
(MIT, original copyright retained), which hunts A1.Flex only. This fork adds
E2.1.Micro, multi-instance (`COUNT`), and webhook notifications.

---

## Quick start

Six steps, top to bottom. Every command is copy-paste.

### 1. Download the binary

Pick your platform from [Releases](https://github.com/lg77xx/oci-free-catcher/releases/latest):

| Platform | File |
|---|---|
| Linux ARM64 (Oracle A1) | `oci-free-catcher-v0.3.1-linux-arm64.tar.gz` |
| Linux x86_64 | `oci-free-catcher-v0.3.1-linux-x64.tar.gz` |
| macOS ARM (M-series) | `oci-free-catcher-v0.3.1-macos-arm64.tar.gz` |
| Windows x64 | `oci-free-catcher-v0.3.1-windows-x64.zip` |

Example (Linux ARM64):

```bash
mkdir -p ~/oci-free-catcher && cd ~/oci-free-catcher
TAG=v0.3.1
curl -L -o oci-free-catcher.tar.gz   "https://github.com/lg77xx/oci-free-catcher/releases/download/${TAG}/oci-free-catcher-${TAG}-linux-arm64.tar.gz"
tar xzf oci-free-catcher.tar.gz
cd "oci-free-catcher-${TAG}-linux-arm64"
chmod +x oci-free-catcher
./oci-free-catcher --version        # → oci-free-catcher 0.3.1
```

Verify the checksum:

```bash
curl -L -o SHA256SUMS   "https://github.com/lg77xx/oci-free-catcher/releases/download/${TAG}/SHA256SUMS"
sha256sum -c SHA256SUMS --ignore-missing
```

No binary for your platform? Build it: `cargo build --release` (Rust 1.92+).

### 2. Give it an OCI API key

One-time. In the OCI web console: top-right avatar → **My profile** →
**API keys** → **Add API key** → **Generate API key pair** → **Download
private key** → **Add**. Copy the "Configuration file preview" it shows.

On the machine that will run the catcher:

```bash
mkdir -p ~/.oci && chmod 700 ~/.oci
# put the downloaded .pem at ~/.oci/oci_api_key.pem
#   (scp it over, or: nano ~/.oci/oci_api_key.pem and paste its contents)
nano ~/.oci/config                  # paste the preview; fix key_file to:
#   key_file=/home/YOU/.oci/oci_api_key.pem
chmod 600 ~/.oci/config ~/.oci/oci_api_key.pem
```

Then prove it works (read-only):

```bash
./oci-free-catcher check
# OK: authenticated to us-sanjose-1 as tenancy ocid1.tenancy...
#   home region: us-sanjose-1 (Always Free applies here)
#   availability domain: XXXX:US-SANJOSE-1-AD-1
```

If `region` is not your home region, fix it in `~/.oci/config` — Always Free
exists **only** in the home region.

### 3. Generate your config

```bash
./oci-free-catcher discover --shape VM.Standard.E2.1.Micro > .env
chmod 600 .env
cat .env
```

`discover` is read-only. It prints your compartment, the availability domain,
a public subnet, and the newest matching (x86_64) Ubuntu image as
ready-to-paste `.env` lines. For the ARM shape, drop the `--shape` flag.

**Check two things in the output:**

- **One `SUBNET_ID` is picked for you** (the first public subnet). Several
  listed? Uncomment the one you want.
- **No `SSH_KEY_FILE` line?** No `.pub` key was found in `~/.ssh`. Add one:

  ```bash
  ls ~/.ssh/*.pub 2>/dev/null || ssh-keygen -t ed25519 -N "" -f ~/.ssh/id_ed25519
  echo 'SSH_KEY_FILE="$HOME/.ssh/id_ed25519.pub"' >> .env
  ```

  That public key goes onto the new instance — keep the matching private key
  on whatever machine you'll SSH from.

### 4. Choose your free allowance

Always Free compute is a **total**, and you can split it. Put one of these in
`.env`:

| You want | Lines to add |
|---|---|
| Both E2.1.Micro instances | `COUNT=2` |
| One full-size A1.Flex ARM box | `SHAPE="VM.Standard.A1.Flex"` + `OCPUS=2` + `MEMORY_GB=12` (re-run `discover` without `--shape` first) |
| Two half-size A1.Flex ARM boxes | A1 lines + `OCPUS=1` + `MEMORY_GB=6` + `COUNT=2` |

Optional extras:

```bash
cat >> .env <<'EOF'
DISPLAY_NAME="e2-micro"
NOTIFY_URL="https://open.feishu.cn/open-apis/bot/v2/hook/xxxx"
COUNT=2
EOF
```

`NOTIFY_URL` — a Feishu/Lark bot webhook (from a group chat: settings →
bots → add custom bot). ntfy, Bark, Slack and any JSON endpoint work too —
see [Notifications](#notifications).

### 5. Test once

```bash
./oci-free-catcher run --max-attempts 1
```

Read the result:

| You see | Meaning |
|---|---|
| `Out of host capacity. (HTTP 500)`, exit | ✅ Everything works. No capacity right now — that's the whole game. Notification "Hunt stopped" should have arrived. |
| Capacity message **but no notification** | Config fine; webhook isn't. Check the `warning: webhook ...` line and your `NOTIFY_URL`. |
| `InvalidParameter` | Wrong OCID, or image/shape architecture mismatch. Fix `.env`. |
| `NotAuthorizedOrNotFound` | An OCID is from another region, or the API key is off. |
| `LimitExceeded` | Quota already full — you already own the instances. |

### 6. Run it for real

```bash
nohup ./oci-free-catcher run > catcher.log 2>&1 &
echo $! > catcher.pid
```

It retries every 5 minutes (`RETRY_INTERVAL=660` for 11, if you prefer), pings
you when an instance lands, and exits once it has `COUNT` of them.

```bash
tail -n 20 catcher.log        # progress
pgrep -af oci-free-catcher    # still alive?
kill $(cat catcher.pid)       # stop
```

---

## Settings reference

Every setting is a `.env` line, a flag, or an environment variable (flag wins).
Credentials come from `~/.oci/config` (`--oci-config`, `--profile` to change).

| Variable | Default | Notes |
|---|---|---|
| `SHAPE` | `VM.Standard.A1.Flex` | `VM.Standard.E2.1.Micro` for x86 micro. Fixed shapes take no `OCPUS`/`MEMORY_GB`. |
| `COMPARTMENT_ID` | — | Tenancy OCID works |
| `AVAILABILITY_DOMAIN` | — | One AD. **E2.1.Micro: this is the only AD setting allowed.** |
| `AVAILABILITY_DOMAINS` | — | Comma-separated, A1.Flex only, rotates per attempt, overrides the single one. |
| `SUBNET_ID` | — | Public subnet OCID |
| `IMAGE_ID` | — | Must match the shape's architecture (x86_64 for E2, aarch64 for A1) |
| `SSH_KEY_FILE` | — | Your `.pub` file; `$HOME` is expanded |
| `OCPUS` / `MEMORY_GB` | — | A1.Flex only. Free totals: 2 OCPU / 12 GB. Must be > 0. |
| `DISPLAY_NAME` | `arm-free-1` / `e2-micro-1` | Instance 2 gets `-2`, instance 3 `-3`, … |
| `COUNT` | `1` | How many to create **this run** (already have one E2 and want the second? `COUNT=1`). |
| `RETRY_INTERVAL` | `300` | Seconds between attempts. Don't go below ~60; Oracle throttles harder and may flag the account. |
| `MAX_ATTEMPTS` | unlimited | Stop after N attempts |
| `BOOT_VOLUME_GB` | 50 | Shares the 200 GB free block-storage pool |
| `NOTIFY_URL` | — | Webhook on success/stop. Alias: `NOTIFY_WEBHOOK`. |

### Multi-instance rules

The hunt continues after a success: next instance is named `-2`, gets a fresh
retry token, and still waits the full interval first — a win never turns into
a burst. `LimitExceeded` **after** at least one win is a normal finish (you
have everything the quota allows); before any win it's an error (quota was
already full when you started).

### Multi-AD rotation (A1.Flex only)

Ashburn/Phoenix/Frankfurt have three ADs; capacity appears in any of them:

```bash
AVAILABILITY_DOMAINS="Abcd:US-ASHBURN-1-AD-1,Abcd:US-ASHBURN-1-AD-2,Abcd:US-ASHBURN-1-AD-3"
```

E2.1.Micro is creatable in only one AD — the catcher refuses a rotation list
for fixed shapes. Which AD? Don't guess: the create-instance page in the
console marks it **Always Free Eligible**. Single-AD regions (San Jose,
Chuncheon, …) have just `AD-1`.

## Notifications

A webhook is POSTed once, when the hunt ends — success or stop.

| Service | `NOTIFY_URL` |
|---|---|
| Feishu / Lark bot | `https://open.feishu.cn/open-apis/bot/v2/hook/...` |
| ntfy | `https://ntfy.sh/your-topic` |
| Bark | `https://api.day.app/your-key` |
| Self-hosted | any `https://` endpoint accepting JSON |

Feishu URLs are detected and get Feishu's exact bot body (including its
non-zero `code` rejection signal). Everything else receives
`{"title": "...", "text": "..."}`. Telegram's shape differs — relay through
ntfy. A failing webhook prints a warning and never fails the hunt. The URL
contains the bot secret, so errors redact it to `<NOTIFY_URL>`.

## Troubleshooting

- **`NotAuthenticated` (401)** — fingerprint in `~/.oci/config` doesn't match
  the console key, `key_file` is wrong, or `region` isn't one your tenancy is
  subscribed to. Encrypted keys aren't supported: `openssl rsa -in key.pem -out key_nopass.pem`.
- **`Out of host capacity` forever** — that's the job. Leave it running. If it
  says `InvalidParameter` *and* "out of capacity", you may be in a region/AD
  that can't create this shape at all — check the console before waiting.
- **`NotAuthorizedOrNotFound`, stops immediately** — an OCID is from another
  region than your profile. All three of `COMPARTMENT_ID`, `SUBNET_ID`,
  `IMAGE_ID` must match the config's region.
- **`LimitExceeded`** — free quota already used. E2: 2 instances; A1: 2 OCPU /
  12 GB total. Delete or shrink existing instances.
- **Image won't boot** — `IMAGE_ID` architecture doesn't match the shape.
  Re-run `discover --shape <SHAPE>`.
- **No desktop notification** — Linux needs a notification daemon (any desktop
  has one); headless boxes should use `NOTIFY_URL` instead.

## Keeping your instance

Oracle [may reclaim](https://docs.oracle.com/en-us/iaas/Content/FreeTier/freetier_topic-Always_Free_Resources.htm)
an Always Free instance idle for 7 days: CPU (95th percentile), network **and**
memory all below 20%. One metric above 20% is enough — give the box a real
job, and set a budget alert (Billing → Budgets) so a charge reaches you the
day it starts.

Allowance for reference (Always Free / home region only): **A1.Flex 2 OCPU +
12 GB total**, up to **2× E2.1.Micro** (⅛ OCPU, 1 GB each), **200 GB** block
storage shared by all volumes.

### PAYG accounts: possibly 4 OCPU / 24 GB free — unverified

Community reports say **Pay-As-You-Go accounts keep the old, larger A1
allowance at no charge** — one tenancy we checked ourselves (created June
2026, running 4 OCPU / 24 GB since) has been billed $0.00 through November
2026. Oracle has never confirmed this, and newer tenancies may differ. If you
upgrade to PAYG:

- Set a **budget alert first** (Billing → Budgets). If the free ride doesn't
  apply to your tenancy, a 4-OCPU A1 running flat-out bills roughly
  $0.01/OCPU-hour — real money, daily.
- Then just try it: set `OCPUS=4`, `MEMORY_GB=24` and run. The API refuses
  (and the catcher stops cleanly) if your account doesn't get it.
- Verify in **Billing → Cost Analysis** before trusting it, and re-check
  after Oracle's next pricing shuffle — they changed the free allowance once
  before, without announcing it.

## How it works

```
loop:
  LaunchInstance  shape=<SHAPE> (shapeConfig only for Flex shapes)
  ├─ success         → report, notify, (continue if COUNT not reached)
  ├─ 4xx             → real problem (auth/OCID/quota): stop so you can fix it
  └─ everything else → wait RETRY_INTERVAL, rotate AD, retry
```

After a network error the same request is resent with the same
`opc-retry-token`, so a lost answer can't create a duplicate instance.

## Development

```bash
cargo test          # unit tests; mock-server tests via OCI_FREE_CATCHER_ENDPOINT
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Crates: `crates/core` (OCI calls + retry loop), `crates/cli` (the binary).
Request signing lives in
[oci-request-signer](https://github.com/deeplabua/oci-request-signer), by the
original author. Release binaries are built from tag pushes by
`.github/workflows/release.yml` (linux-arm64 only, for now).

## Legal

Calls the official OCI API with your own key at a polite interval — nothing
Oracle's console doesn't do. You're responsible for your account's terms.
MIT — see [LICENSE](LICENSE); forked from
[deeplabua/oci-arm-catcher](https://github.com/deeplabua/oci-arm-catcher), and
the original A1-only version lives there.
