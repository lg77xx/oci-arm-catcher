# 改造方案：从抢 A1.Flex (ARM) 改为抢 VM.Standard.E2.1.Micro (x86)

> 本文档是**设计说明书**，不含任何代码改动。评审用。
> 目标仓库 `H:/oci-e2-micro/oci-arm-catcher`（上游 `deeplabua/oci-arm-catcher` v0.1.11）。

---

## 0. 结论先行

| 项 | 结论 |
|---|---|
| 改动文件数 | **4 个 Rust 文件 + `.env.example` + `README.md`**，其中 2 个只是文案/测试 |
| 核心代码改动量 | 约 **40 行**（`api.rs` 3 处、`settings.rs` 1 段、`run.rs` 3 处） |
| 是否需要新依赖 | **不需要**。`shape_config` 变 `Option<...>` 用的就是已有的 `serde` |
| 是否需要改 `catcher.rs`（重试循环） | **不需要**。错误分类逻辑对所有机型通用 |
| 是否需要编译环境 | **需要** Rust 1.92+（当前这台机器 `rustc`/`cargo` 都不存在，见 §6） |
| 配置文件格式 | **保持 `.env`**，新增一个 `SHAPE` 变量，再用 `targets/*.env` 做两套预设（见 §6.7）。不做 `.ini`/`.toml`，不写死在 Rust。 |
| **自审结论（§9）** | 方案可推进。发现 **3 处必须改**（多 AD 区域 E2 只能建在一个 AD → `discover` 会给出错误的 AD 列表；`discover > .env` 丢了 `SHAPE`；Windows 本机编译缺 MSVC）+ 4 处可瘦身 |
| 风险点 | `shape_config: Option` 会牵动 3 处测试；`discover` 的镜像过滤要从 `shape=` 改成 `shape=` 同值变量化 |

一条硬事实：**`VM.Standard.E2.1.Micro` 是 Fixed Shape，OCI 对 Fixed Shape 传入 `shapeConfig` 直接回 `400 InvalidParameter`**，而本工具的 `classify()` 把 400 当致命错误 → 熔断退出。所以第 1 项改动是**必须的**，不是优化。

---

## 1. 代码现状（改动锚点）

先把事实摆清楚，评审时好对照。

### 1.1 `crates/core/src/api.rs`

```rust
// L10-11
/// The Always Free Ampere shape.
pub const A1_FLEX: &str = "VM.Standard.A1.Flex";

// L27-28：shape_config 是**非 Option**，序列化必然发出 shapeConfig
    /// OCPUs and memory for a flexible shape.
    pub shape_config: ShapeConfig,

// L196-206：discover 查镜像时把 A1_FLEX 硬编码进 query
    fn a1_images(&self, compartment_id: &str, operating_system: &str) -> Result<Vec<Image>> {
        self.get(
            "iaas",
            &format!(
                "{API}/images?compartmentId={}&operatingSystem={}&shape={A1_FLEX}\
                 &sortBy=TIMECREATED&sortOrder=DESC&limit=20",
```

### 1.2 `crates/cli/src/settings.rs`

```rust
// L132   显示名默认 "arm-free-1"
// L176   shape: A1_FLEX.to_owned(),
// L177-180 shape_config: ShapeConfig { ocpus: ..., memory_in_gbs: ... }
// L160-168 必填项校验里 OCPUS / MEMORY_GB 是无条件必填
```

### 1.3 `crates/cli/src/run.rs`

```rust
// L75-79  启动横幅硬编码 A1_FLEX 并直接读 d.shape_config.ocpus
// L238    discover 调用 client.a1_images(...)
// L185-190 hint_for 的 LimitExceeded 提示写的是 A1 额度
```

### 1.4 `legacy/oci-arm-catcher.sh`（Bash 版，可选改）

```bash
# L208  REQUIRED=(COMPARTMENT_ID IMAGE_ID SUBNET_ID SSH_KEY_FILE OCPUS MEMORY_GB DISPLAY_NAME)
# L243  echo "Shape: VM.Standard.A1.Flex  |  OCPU: $OCPUS  |  RAM: ${MEMORY_GB}GB"
# L277  --shape               "VM.Standard.A1.Flex" \
# L278  --shape-config        "{\"ocpus\": $OCPUS, \"memoryInGBs\": $MEMORY_GB}" \
```
以及 `legacy/scripts/get-config.sh` L80/L84 的 `--shape "VM.Standard.A1.Flex"`。

**结论：`catcher.rs`（重试/分类/AD 轮换/retry-token）完全不需要动。** 已核对：`classify()` 只看 message 里的 "out of host capacity"/"out of capacity"、status 429、>=500；没有机型相关分支。

---

## 2. 改动清单（逐处，可照做）

### 改动 1（核心）— `crates/core/src/api.rs`

**1a. 常量：把机身常量generalize**

```rust
/// The Always Free Ampere shape (ARM).
pub const A1_FLEX: &str = "VM.Standard.A1.Flex";
/// The Always Free AMD micro shape (x86_64, fixed size: 1/8 OCPU, 1 GB).
pub const E2_MICRO: &str = "VM.Standard.E2.1.Micro";
```
> 保留 `A1_FLEX` 常量名不删（`lib.rs` 有 re-export，删了会破坏对外 API）。`E2_MICRO` 只在测试里用，但和 `A1_FLEX` 对称、自解释，留。**不加 `DEFAULT_SHAPE`**：默认就是 `A1_FLEX`，再起个名字是同一个值的别名（§9.4）。

**1b. `LaunchDetails.shape_config` 改为可选**

```rust
    /// Shape name.
    pub shape: String,
    /// OCPUs and memory — **flexible shapes only**. Fixed shapes (e.g.
    /// `VM.Standard.E2.1.Micro`) must omit it or OCI answers 400 InvalidParameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape_config: Option<ShapeConfig>,
```

这是**唯一一处会引发编译错误的改动**，它会让下面 3 处测试和 `settings.rs` 编译失败，必须一起改：
- `crates/core/src/api.rs` L230-235（`launch_details_serialize_to_oci_field_names` 测试）
- `crates/core/src/catcher.rs` L238-241（`plan()` 测试辅助函数）
- `crates/cli/src/settings.rs` L177、L267、L288（`plan()` 与 2 个断言）

**1c. 加一个"要不要 shapeConfig"的判定，只写一次**

```rust
/// Flexible shapes (`.Flex`) take a `shapeConfig`; fixed shapes must not.
pub fn is_flex(shape: &str) -> bool {
    shape.ends_with(".Flex")
}
```
> 用在 `settings.rs` 决定填 `Some(...)` 还是 `None`。放在 `api.rs` 而不是散在 CLI 里，是因为这是 OCI API 语义，不是 CLI 语义。

**1d. `Api::a1_images` 改名并接受 shape 参数**

```rust
    /// Images for `operating_system` that run on `shape`, newest first.
    fn shape_images(
        &self,
        compartment_id: &str,
        operating_system: &str,
        shape: &str,
    ) -> Result<Vec<Image>>;
```

实现：

```rust
    fn shape_images(
        &self,
        compartment_id: &str,
        operating_system: &str,
        shape: &str,
    ) -> Result<Vec<Image>> {
        self.get(
            "iaas",
            &format!(
                "{API}/images?compartmentId={}&operatingSystem={}&shape={}\
                 &sortBy=TIMECREATED&sortOrder=DESC&limit=20",
                encode(compartment_id),
                encode(operating_system),
                encode(shape)
            ),
        )
    }
```
> `shape` 也过 `encode()`：它是用户可填的变量了，不再是我们自己的常量。
> **保留旧方法名亦可**（`fn a1_images(...) { self.shape_images(c, os, A1_FLEX) }` 默认方法）以免破坏外部调用者。上游只有 CLI 一个调用点，建议**直接改名**，不留兼容壳子。若评审倾向于保守，加一行默认方法即可。

**1e. `lib.rs` 导出**

```rust
pub use api::{A1_FLEX, Api, Instance, LaunchDetails};
```
→
```rust
pub use api::{A1_FLEX, Api, E2_MICRO, Instance, LaunchDetails, is_flex};
```

---

### 改动 2 — `crates/cli/src/args.rs`：新增 `--shape` / `SHAPE`

`LaunchArgs` 里加：

```rust
    /// Shape to launch [default: VM.Standard.A1.Flex]. Fixed shapes such as
    /// `VM.Standard.E2.1.Micro` ignore OCPUS/MEMORY_GB.
    #[arg(long, env = "SHAPE")]
    pub shape: Option<String>,
```

同时 `LaunchArgs::or()` 里补一行（否则 `run` 子命令后的优先级合并会丢这个字段）：

```rust
            shape: self.shape.clone().or_else(|| before.shape.clone()),
```

> `OCPUS` / `MEMORY_GB` 的 doc 注释顺手改一句为"仅 Flex 机型需要"。

---

### 改动 3 — `crates/cli/src/settings.rs`：唯一实质逻辑改动

**3a. 读 SHAPE，并按是否 Flex 决定必填项**

```rust
    let shape = pick(args.shape.clone(), file, "SHAPE")?.unwrap_or_else(|| A1_FLEX.to_owned());
```

必填校验列表改为条件式：

```rust
    let mut missing = Vec::new();
    for (name, set) in [
        ("COMPARTMENT_ID", compartment_id.is_some()),
        ("AVAILABILITY_DOMAIN(S)", !availability_domains.is_empty()),
        ("SUBNET_ID", subnet_id.is_some()),
        ("IMAGE_ID", image_id.is_some()),
        ("SSH_KEY_FILE", ssh_key_file.is_some()),
    ] {
        if !set {
            missing.push(name);
        }
    }
    // OCPUS / MEMORY_GB 只在弹性机上必填。
    if is_flex(&shape) {
        for (name, set) in [
            ("OCPUS", ocpus.is_some()),
            ("MEMORY_GB", memory_gb.is_some()),
        ] {
            if !set {
                missing.push(name);
            }
        }
    }
```

**3b. 建 plan 时按 Flex 决定 `shape_config`**

```rust
    if is_flex(&shape) && (ocpus.is_none() || memory_gb.is_none()) {
        // 已在上面报 missing，这里不重复
    }
    ...
    Ok(Plan {
        details: LaunchDetails {
            availability_domain: String::new(),
            compartment_id: compartment_id.unwrap_or_default(),
            display_name,
            shape: shape.clone(),
            shape_config: is_flex(&shape).then(|| ShapeConfig {
                ocpus: ocpus.unwrap_or_default(),
                memory_in_gbs: memory_gb.unwrap_or_default(),
            }),
            ...
```

> `.then(|| ...)` 是 std 的 `bool::then`，不引入新依赖。固定机型时 `OCPUS`/`MEMORY_GB` 即使 `.env` 里留着也会被忽略，不会导致 400。

**3c. DISPLAY_NAME 默认值**

```rust
    let display_name = pick(args.display_name.clone(), file, "DISPLAY_NAME")?
        .unwrap_or_else(|| if is_flex(&shape) { "arm-free-1" } else { "e2-micro-1" }.into());
```
> 纯粹是好看。若评审认为无意义的 churn，可保留 `"arm-free-1"` 不动——不影响功能。

**3d. 测试**（`settings.rs` 底部）
- L267 `plan.details.shape_config.ocpus` → `plan.details.shape_config.unwrap().ocpus`
- L288 同上
- 新增一个测试：固定机型不带 shapeConfig、且缺 OCPUS/MEMORY_GB 也不报 missing

```rust
    #[test]
    fn fixed_shape_omits_shape_config_and_ocpus() {
        let dir = tempfile::tempdir().unwrap();
        let mut file = env_with_key(dir.path());
        file.remove("OCPUS");
        file.remove("MEMORY_GB");
        file.insert("SHAPE".into(), E2_MICRO.into());
        let plan = plan(&LaunchArgs::default(), &file).unwrap();
        assert_eq!(plan.details.shape, E2_MICRO);
        assert!(plan.details.shape_config.is_none());
        let json = serde_json::to_value(&plan.details).unwrap();
        assert!(json.get("shapeConfig").is_none(), "OCI 400s on shapeConfig for E2.1.Micro");
    }
```
> 最后那条 `serde_json` 断言是本改动的**唯一次面向真实 API 的回归保护**，值得留。

---

### 改动 4 — `crates/core/src/api.rs` 测试

`launch_details_serialize_to_oci_field_names`（L229 附近）：
```rust
            shape_config: Some(ShapeConfig { ocpus: 2.0, memory_in_gbs: 12.0 }),
```
并在末尾补一条固定机型的断言：
```rust
        // Fixed shape: no shapeConfig at all.
        let mut micro = details.clone();
        micro.shape = E2_MICRO.into();
        micro.shape_config = None;
        let json = serde_json::to_value(&micro).unwrap();
        assert!(json.get("shapeConfig").is_none());
```

### 改动 5 — `crates/core/src/catcher.rs` 测试

L238-241：`shape_config: Some(ShapeConfig { ... })`。**只改这一行结构，逻辑零改动。**

### 改动 6 — `crates/cli/src/run.rs`

**6a. 横幅（L74-79）**

```rust
    let d = &plan.details;
    match &d.shape_config {
        Some(size) => println!(
            "Region: {}  |  {}  |  OCPU: {}  |  RAM: {} GB",
            client.region(), d.shape, size.ocpus, size.memory_in_gbs
        ),
        None => println!("Region: {}  |  {}  |  fixed size", client.region(), d.shape),
    }
```
> 顺便修掉原来的 `{A1_FLEX}` 直接插值（那是格式串里的常量标识符，改成变量后必须用 `{}`）。

**6b. discover（L238）**

```rust
    let images = client.shape_images(&compartment, &args.os, &shape)?;
    println!("SHAPE=\"{shape}\"");    // ← 不能漏，见 §9.2
    match images.first() {
        Some(image) => println!(
            "IMAGE_ID=\"{}\"  # {}",
            image.id,
            image.display_name.as_deref().unwrap_or(&args.os)
        ),
        None => println!(
            "# No image for shape {shape} and \"{}\"; try --os \"Oracle Linux\"",
            args.os
        ),
    }
```

**多 AD 区域必须改（§9.1）**：Oracle 文档明写 *"Instances using the VM.Standard.E2.1.Micro shape can only be created in one availability domain"*，但 `discover` 现在无条件把**全部** AD 打成 `AVAILABILITY_DOMAINS="AD-1,AD-2,AD-3"`，于是轮换会命中 2 个永远没货的 AD。修法：E2 时只打第一个 AD：

```rust
    if names.len() > 1 && is_flex(&shape) {
        println!("AVAILABILITY_DOMAINS=\"{}\"", names.join(","));
    } else if let Some(ad) = names.first() {
        println!("AVAILABILITY_DOMAIN=\"{ad}\"");
    }
```
> 哪个 AD 有货 Oracle 没说，控制台建实例时能试出来；轮换对 E2 没意义（文档只说"一个 AD"），所以 `targets/e2-micro.env` 里**只填单数** `AVAILABILITY_DOMAIN`。

`DiscoverArgs` 加：
```rust
    /// Shape to find an image for [default: SHAPE in .env, else A1.Flex].
    #[arg(long, env = "SHAPE")]
    pub shape: Option<String>,
```
并在 `discover()` 里按 `pick` 的既有模式解析：
```rust
    let shape = args.shape.clone()
        .or_else(|| env_file.get("SHAPE").cloned())
        .unwrap_or_else(|| A1_FLEX.to_owned());
```
> 必须有 `--shape`：典型流程是 `discover > .env`，此时 `.env` **还不存在**，没法靠文件传 `SHAPE`。`env = "SHAPE"` 让 `SHAPE=... oci-arm-catcher discover` 也能用。clap 的 arg id 按子命令隔离，与顶层 `LaunchArgs.shape` 不冲突。
> 另外一个可选增强：`args.os` 默认值 `"Canonical Ubuntu"` 在 x86 上没问题（Ubuntu 有 x86_64 镜像），无需改。

**6c. `hint_for` 的 LimitExceeded 文案（L185-190）**

```rust
        (_, "LimitExceeded") => {
            "You are over your Always Free allowance. A1.Flex: 2 OCPU / 12 GB in total; \
             E2.1.Micro: 2 micro instances. Lower OCPUS / MEMORY_GB or remove existing instances."
        }
```

**6d. `discover` 结尾（L~256）**

```rust
    println!("OCPUS=2\nMEMORY_GB=12");
```
→ 仅当 shape 是 Flex 时打印：
```rust
    if is_flex(&shape) {
        println!("OCPUS=2\nMEMORY_GB=12");
    }
```
> 否则用户会照着输出填 OCPUS 进 `.env`，虽然现在被忽略不会 400，但容易误导。

---

### 改动 7（可选，二选一才做）— `legacy/oci-arm-catcher.sh`

Bash 版 5 分钟能跑、不用编译，但也意味着要装 OCI CLI + Python 3。改法：

```bash
SHAPE="${SHAPE:-VM.Standard.A1.Flex}"
SHAPE_ARGS=(--shape "$SHAPE")
if [[ "$SHAPE" == *".Flex" ]]; then
    SHAPE_ARGS+=(--shape-config "{\"ocpus\": $OCPUS, \"memoryInGBs\": $MEMORY_GB}")
fi
```
- `REQUIRED` 里把 `OCPUS MEMORY_GB` 从无条件必填挪出来（仅 Flex 时校验）
- L243 横幅改 `$SHAPE`
- L277-278 用 `"${SHAPE_ARGS[@]}"` 替换两行
- `legacy/scripts/get-config.sh` 两处 `--shape` 改成 `"${SHAPE:-VM.Standard.A1.Flex}"`

**建议：不做。** 理由见 §7——同一件事维护两份实现是纯负债。

---

## 3. 配置（我要准备什么）

### 3.1 一次性凭证（Rust 与 Bash 两条路都需要）

1. OCI 控制台 → **My Profile → API Keys → Add API Key**，下载 `*.pem` 私钥（只给一次）。
2. 拿到的 `~/.oci/config` 大致长这样（路径按你的操作系统，Windows 是 `C:\Users\<你>\.oci\config`）：
```ini
[DEFAULT]
user = ocid1.user.oc1..aaaa....
fingerprint = aa:bb:cc:...
tenancy = ocid1.tenancy.oc1..aaaa....
region = ap-singapore-1        # 必须填「主区域(home region)」——Always Free 只认主区域
key_file = C:\Users\你\.oci\oci_api_key.pem
```
3. 验证：`oci-arm-catcher check`（Rust）或 `oci iam region-subscription list`（Bash 版）。**通过标准**：打印 `OK: authenticated to <region> as tenancy <tenancy>` 且没有 "not your home region" 警告。

### 3.2 `.env`（从 `.env.example` 复制）

> **配置形态与完整成品稿见 §6.5 / §6.7 / §6.8**（含「每个变量后附可选免费值」的建议结论）。
> 下面只是抢 E2 Micro 的最小可用版本，正式稿用 §6.8 那份。

```dotenv
COMPARTMENT_ID="ocid1.tenancy.oc1..你的"           # 根 compartment 就填 tenancy OCID
SHAPE="VM.Standard.E2.1.Micro"
DISPLAY_NAME="e2-micro-1"
AVAILABILITY_DOMAIN="<region>:<REGION>-1-AD-1"      # discover 会给你
SUBNET_ID="ocid1.subnet.oc1..你的"                  # 必须是允许公网 IP 的 public subnet
IMAGE_ID="ocid1.image.oc1..你的"                    # x86_64 镜像！见 §3.3
SSH_KEY_FILE="$HOME/.ssh/id_ed25519.pub"
RETRY_INTERVAL=300
# OCPUS / MEMORY_GB 不写（固定机型不用）
```

> `AVAILABILITY_DOMAINS`（复数、轮换）同样可用，E2.1.Micro 也吃 AD 轮换，多 AD 区域（法兰克福、凤凰城）填上能提高命中率。
> `.env` 已在 `.gitignore` 里，不会被提交。

### 3.3 IMAGE_ID 怎么拿（最容易踩的坑）

**必须是 x86_64/AMD 镜像。** A1 用的 `aarch64` 镜像在 E2.1.Micro 上直接 400。

改完后用 `oci-arm-catcher discover --shape VM.Standard.E2.1.Micro`（读 `.env` 里的 SHAPE 则连参数都不用给），或用 OCI CLI：

```bash
oci compute image list --compartment-id <COMPARTMENT_ID> \
  --operating-system "Canonical Ubuntu" \
  --shape VM.Standard.E2.1.Micro \
  --sort-by TIMECREATED --sort-order DESC --limit 5
```
（`--operating-system "Oracle Linux"` 亦可。**别**用 `--shape VM.Standard.A1.Flex`，那会筛出 ARM 镜像。）

### 3.4 网络前置（没配 subnet 会卡在 404）

- 一个 VCN（控制台 **VCN Wizard → "VCN with Internet Connectivity"** 最快）。
- 一个 **public subnet**，确认 **"Prohibit public IP"** 是关的（`discover` 靠这个筛）。
- 不需要先开安全列表就能抢到机器，但抢到后要能 SSH 才进得去：Ingress 22/tcp 从你的 IP。

### 3.5 免费额度核对（E2 vs A1 是两套独立额度）

| 机型 | Always Free 额度 | 备注 |
|---|---|---|
| `VM.Standard.E2.1.Micro` | **最多 2 台**，1/8 OCPU + 1 GB /台 | 与 A1 额度**互不影响**，可以同时拥有 |
| `VM.Standard.A1.Flex` | 2 OCPU + 12 GB 合计（2026-06-15 起） | 本文档不抢这个 |
| 块存储 | 200 GB 合计（boot + block） | 每台默认 50 GB boot，2 台 = 100 GB，够 |

> 所以：抢到 E2 之后，`LimitExceeded` 只会在你已经握着 2 台的时候出现——这正好说明策略生效了。

> **多 AD 区域的限制（Oracle 文档原文）**：*"Instances using the VM.Standard.E2.1.Micro shape can only be created in one availability domain."* 所以 E2 **不要**配 `AVAILABILITY_DOMAINS` 轮换，只配单个 `AVAILABILITY_DOMAIN`。详见 §9.1。

---

## 4. 执行顺序（谁依赖谁）

```
改动 1b (Option)  ──► 引起编译错误 ──► 改动 1e, 2, 3, 4, 5, 6 必须同时落地
改动 1c/1d       ──► 改动 3b, 6b 依赖
改动 7（Bash）    ──► 独立，可跳过
```
**一次性提交，不要分批**——`shape_config` 的 `Option` 化是签名变更，中间态编译不过。

---

## 5. 验收（改完必须跑）

上游 `ci.yml` 实际跑的（已核对，照抄即可）：
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```
> `--locked` 会按 `Cargo.lock` 原样装依赖；本方案不加依赖，所以 lock 不会变。

**上真机前先只读验证（不消耗任何额度、不会真的创建实例）：**
```bash
./target/release/oci-arm-catcher check                        # 认证 OK
./target/release/oci-arm-catcher discover --shape VM.Standard.E2.1.Micro --os "Canonical Ubuntu"
                                                              # 输出 x86 镜像 OCID，且 IMAGE_ID 行没有 OCPUS
```

**首次真实抢机建议限次**，避免误配置无限重试：
```bash
./target/release/oci-arm-catcher run --max-attempts 1
```
看到一次 `Attempt #1` 的结果就好：若是 `Out of host capacity` → 配置正确，去掉 `--max-attempts` 挂后台；
若是 `400 InvalidParameter` → `shapeConfig` 或 `IMAGE_ID` 架构填错了，回到 §2/§3.3。

---

## 6. 环境（当前这台机器缺东西）

```
rustc --version  → command not found
cargo --version  → command not found
```
需要装 Rust 1.92+（`rustup`）。另外仓库有 `[workspace.metadata.dist]` + GitHub Actions，若打算在自己机器上跑后台，走 `cargo build --release` 即可，不必用 dist。

**本机是 Windows**（`H:\` + Git Bash）：
- `rustup` 默认装 `x86_64-pc-windows-msvc` 工具链，它**要求先装 Visual Studio Build Tools（勾 "Desktop development with C++"，约 2–6 GB）**。本仓库是纯 Rust + rustls，但 `ring` 含汇编，MSVC 工具链下照样要链接器。不装会卡在 `error: linker 'link.exe' not found`。
- 产物路径是 `target/release/oci-arm-catcher.exe`（不是 §5 写的无后缀名）。
- **如果最终是部署到 Linux VPS 上跑**：Windows 不能直接编出 Linux 二进制。三条路，按省事排：
  1. **GitHub Actions**：仓库自带 `release.yml`（cargo-dist）已经配了 `x8664-unknown-linux-gnu` 目标——但别直接打 tag，它还会尝试推上游的 Homebrew tap 和 crates.io（会失败/不该推）。只在**自己的 fork** 里把 `Cargo.toml` 的 `[workspace.metadata.dist]` 的 `tap` 和 `publish-jobs` 删掉再打 tag；或只借用 `ci.yml` 的 `cargo build --release` 步骤自己写个 10 行 workflow。
  2. **WSL2** 里 `cargo build --release`，把二进制 `scp` 上去。
  3. **在 VPS 上直接编**：需要 `gcc`（`ring` 要 C 编译器）+ 约 1 GB 内存/磁盘；1 GB 的 E2 micro 本身能编，但先开 1 GB swap，否则 OOM。
- 网络在国内的话 `rustup` / crates.io 可能要镜像（`RUSTUP_DIST_SERVER` + `~/.cargo/config` 的 `[source.crates-io] replace-with`），这是环境问题不是代码问题。

`legacy/` 那条路需要 `oci` CLI（Python 3）——**如果不改 Rust，这条路更省事，但要多装两样东西**。

---

---

## 6.5 配置文件形态：为什么是 `.env` 而不是 `target.ini`（新增，待评审）

你的提议拆开看是**两个独立的诉求**，一个该做，一个不该做。

### 诉求 A：每个变量后面写上「可选的免费值」 → **该做，纯文档，0 行代码**

`settings.rs::parse_env` 已经支持 `#` 注释（含**行尾**注释：`env_value()` 在 `#` 前有空白处截断），`discover` 自己就往同一行写 `# Oracle Linux ...`。所以「变量 + 同行说明 + 另一行备选值」这件事，`.env` 天然支持，不需要任何新格式。

做法：把 `.env.example` 扩写成带备选值注释的版本（内容见下面 §6.8 的成品稿）。
**收益**：一次就能看出 E2 / A1 各自该填什么、哪个变量是 Flex 专属、哪些值是免费额度上限内的。
**成本**：0 行代码。

### 诉求 B：`.ini` 的分段 `[e2_micro]` / `[a1_flex]` → **不建议做**

三个硬理由：

1. **会打断 legacy Bash 路径。** `legacy/oci-arm-catcher.sh` 用 `source "$ENV_FILE"` 读配置（L191）。bash 遇到 `[e2_micro]` 会当作命令执行，报 `[e2_micro]: command not found`（不致命但每次启动刷错误，且 `set -e` 环境下有风险）。要救就得给 bash 加一层 grep 解析 shim——**同一个配置要被两套解析器读**，这是负资产。
2. **`.env` 已经是事实标准，且是评论区见过最多的形态。** 上游 README、`discover > .env`、`legacy/README.md` 全部指向 `.env`。改成 `.ini` 等于 fork 掉文档体系，未来 `git merge upstream` 全是冲突。
3. **分段唯一的价值是「一个文件管多个抢机目标」，而这件事有 0 行代码的解法**：

```bash
# targets/e2-a.env  targets/e2-b.env  targets/a1.env —— 各一份扁平 KEY=value
for f in targets/*.env; do nohup ./target/release/oci-arm-catcher --env-file "$f" > "$f.log" 2>&1 & done
```

一个进程一个目标，互不干扰，日志天然分开，`opc-retry-token` 各自随机（不会互相顶掉）。**这就是 `--profile` 想做的事，用 shell 做完了。**

> 真要 `.ini` 分段（比如让非技术的家人改配置），实现成本也确实是 15 行左右：`load_env_file` 里按 `[name]` 切块 + `--profile` 选块，只用手写字符串处理，不引新依赖（`rust-ini` 是没必要的新依赖）。但它换来的是上面三项损失，所以**排队等真实需求出现**，这正是 `ponytail:` 的做法。

### 一个必须注意的坑：`target.ini` 不受 `.gitignore` 保护

`.gitignore` 现在只忽略：
```
.env
*.env
!.env.example
```
改名成 `target.ini` 后，**带真实 OCID / 租户信息的配置会被 git 跟踪并可能被 commit**。若最终采用 `target.ini`，`.gitignore` 必须同步加：
```
 target.ini
targets/
!target.ini.example
```
这一条比格式之争重要得多——`.env` 选得对，一半原因是它**已经在忽略名单里**。

### 结论

| 方案 | 代码量 | 保留 legacy Bash | 多目标 | 建议 |
|---|---|---|---|---|
| `.env` + 带备选值的注释（现状扩展） | **0 行** | ✅ | 用 `targets/*.env` + shell | **采用** |
| `.env` + 分段 `[profile]` | ~15 行 | ❌（需 shim） | ✅ 一个文件 | 不做，等需求 |
| 方案 B：`targets/*.env` 两文件 | **0 行** | ✅ `source targets/e2-micro.env` | ✅ 天然支持 | **推荐** |
| `target.ini`（扁平 KEY=value，仅改名） | 0 行 + 改 `.gitignore` | ✅（ini 允许 `k=v`） | 同上 | 等价于方案 1，但丢了 `.env` 的忽略规则惯性 | 不推荐 |

---

---

## 6.7 方案三：两层拆成「凭证 / 目标预设」文件（待评审，替代 §6.5 的结论）

你这个想法是对的，但它有一个关键事实需要先纠正：**你要拆的那一层已经拆好了，而且不需要任何代码。**

### 6.7.1 现状：三层里的第一层早就独立

| 层 | 存在哪里 | 是否已独立 | 说明 |
|---|---|---|---|
| **凭证**（user / fingerprint / tenancy / key_file / region） | `~/.oci/config` + `*.pem` | ✅ **已独立** | 上游 `Profile::load()` 直读它；`.gitignore` 已忽略 `*.pem` / `oci_api_key*` / `~/.oci/` |
| **目标参数**（SHAPE / IMAGE_ID / OCPUS / DISPLAY_NAME） | `.env` | ❌ 混在一起 | 本文档要拆的就是这层 |
| **共享资源**（COMPARTMENT_ID / SUBNET_ID / SSH_KEY_FILE / RETRY_INTERVAL） | `.env` | ❌ 混在一起 | 两个目标都会用到 |

`.env.example` 自己就写了：「Nothing here is secret on its own (OCIDs are not credentials)」。所以**把 token/key 从 `.env` 里搬出去**这件事没有可搬的东西——它从来就不在 `.env` 里。真正要拆的是「目标预设」和「共享 OCID」。

### 6.7.2 那么「写死两个配置」应该写死在哪？

**写在两个 `.env` 文件里，不要写在 Rust 常量里。**

理由是硬的：Rust 常量**只能写死机型相关的 3 个字段**（`shape`、`shape_config` 有无、`DISPLAY_NAME`），因为 `IMAGE_ID` / `COMPARTMENT_ID` / `SUBNET_ID` 是每人不同的，不可能硬编码。于是：

| | 写死在 Rust（`Target` enum） | 写死在文件（`targets/*.env`） |
|---|---|---|
| 改预设内容 | 改代码 + **重新编译**（在 1 GB 小 VPS 上编译 Rust 很痛） | 改文本 + 直接重跑 |
| 与 legacy Bash 共用 | ❌ 要另写一份逻辑 | ✅ `source` 直接读 |
| 未来加第三个免费机型 | 改 enum + match + 重编译 | 新建一个 `.env` 文件 |
| 能覆盖 IMAGE_ID / SUBNET_ID | ❌ 做不到 | ✅ 当然 |
| 代码量 | ~30 行（enum + match + 两处分支） | **0 行** |

也就是说：写死在 Rust 里，花了 30 行，换到的只是 3 个字段的快捷方式，而且改什么都得重编译。**而写死成文件，`--env-file` 这个 flag 已经现成，0 行代码。**

### 6.7.3 落地形态（0 行代码版）

```
.oci/oci_api_key.pem        ← 凭证（已独立，已不在 git）
.oci/config                 ← 凭证（已独立，已不在 git）
targets/e2-micro.env        ← 目标预设：x86 固定规格
targets/a1-flex.env         ← 目标预设：ARM 弹性规格
```

`targets/e2-micro.env`：
```dotenv
SHAPE="VM.Standard.E2.1.Micro"
DISPLAY_NAME="e2-micro-1"
IMAGE_ID="ocid1.image.oc1..xxxx"     # 必须是 x86_64！
# OCPUS / MEMORY_GB 故意不写：固定规格传了反而 400
COMPARTMENT_ID="ocid1.tenancy.oc1..xxxx"
AVAILABILITY_DOMAIN="xxxx:XX-XXXXXXX-1-AD-1"
SUBNET_ID="ocid1.subnet.oc1..xxxx"
SSH_KEY_FILE="$HOME/.ssh/id_ed25519.pub"
RETRY_INTERVAL=300
```

`targets/a1-flex.env`：
```dotenv
SHAPE="VM.Standard.A1.Flex"
DISPLAY_NAME="arm-free-1"
IMAGE_ID="ocid1.image.oc1..xxxx"     # 必须是 aarch64！
OCPUS=2
MEMORY_GB=12
COMPARTMENT_ID="ocid1.tenancy.oc1..xxxx"
AVAILABILITY_DOMAIN="xxxx:XX-XXXXXXX-1-AD-1"
SUBNET_ID="ocid1.subnet.oc1..xxxx"
SSH_KEY_FILE="$HOME/.ssh/id_ed25519.pub"
RETRY_INTERVAL=300
```

直接用：
```bash
./target/release/oci-arm-catcher --env-file targets/e2-micro.env
./target/release/oci-arm-catcher --env-file targets/a1-flex.env
# 或两个并行（额度独立，互不影响）：
nohup ./target/release/oci-arm-catcher --env-file targets/e2-micro.env > e2.log 2>&1 &
nohup ./target/release/oci-arm-catcher --env-file targets/a1-flex.env > a1.log 2>&1 &
```

> **代价：3 行 OCID（COMPARTMENT_ID / SUBNET_ID / SSH_KEY_FILE）在两边重复。** 如果你受不了重复，往下走 6 行代码版；如果不介意，**上面就是全部，一行代码都不改**。

### 6.7.4 可选的 6 行代码：加一层共享文件

如果确实不想重复 OCID，`settings.rs::load_env_file` 改成读两个再合并（后读的覆盖先读的）：

```rust
/// Shared defaults + a per-target preset. Later file wins on conflicts.
pub fn load_env_files(common: &CommonArgs, shared: Option<&Path>) -> Result<(Vec<PathBuf>, EnvFile)> {
    let mut vars = EnvFile::new();
    let mut paths = Vec::new();
    for p in [shared, common.env_file.as_deref()].into_iter().flatten() {
        if p.is_file() {
            vars.extend(parse_env(&std::fs::read_to_string(p)?));
            paths.push(p.to_path_buf());
        }
    }
    Ok((paths, vars))
}
```

配一个新的 `--env-shared` flag（4 行，含 doc 注释），默认找 `./env.shared`。代码量合计 **≈10 行**。

> **建议不做。** 3 行 OCID 重复的成本低于 10 行代码 + 一个新 flag + 新文档的成本。（而且真实使用中 OCID 几乎不变，重复不会痛。）`ponytail:` 升级路径就是上面这个函数，真觉得痛时再加。

### 6.7.5 如果非要 `--target e2` 这个语法（可选，约 12 行）

```rust
    /// Pick a shipped preset by name (e2 / a1) instead of a raw --env-file.
    #[arg(long, global = true, value_name = "NAME")]
    pub target: Option<String>,
```

`run.rs` 里：`--target X` → `targets/X.env`（`--env-file` 优先）。12 行左右，不引入新格式，也不写 Rust 常量。

**但它的收益只是「少打 18 个字符」**（`--target e2` vs `--env-file targets/e2-micro.env`），代价是一个新 flag、新文档、和新错误路径（`targets/e2.env` 不存在时怎么办）。且会影响 shell script 等价物。→ **建议不做**，用 shell alias 或一个 2 行 wrapper 脚本更省：

```bash
# catch-e2.sh / catch-a1.sh
./target/release/oci-arm-catcher --env-file "$(dirname "$0")/targets/e2-micro.env" "$@"
```

### 6.7.6 `.gitignore`

现有规则 `.env` / `*.env` / `!.env.example` 已经把 `targets/e2-micro.env` 忽略掉了（`*.env` 匹配任意目录），**真实配置不会被 commit**。唯一要加的是让模板可提交：
```
!*.env.example
```
（现有 `!.env.example` 只放行根目录那一个；`targets/e2-micro.env.example` 这种名字会被 `*.env` 吞掉。）

---

### 6.7.7 结论（三套方案最终对比）

| 方案 | 代码量 | 凭证独立 | 目标预设 | 不重复 | 改预设要重编译 | 保留 legacy `source` |
|---|---|---|---|---|---|---|
| A. 单个 `.env` + `SHAPE` 变量（§6.5/§6.8） | 0 | ✅（本来就在 `~/.oci/config`） | 一个变量 | — | 否 | ✅ |
| **B. `targets/*.env` 两个文件（本节 §6.7.3）** | **0** | ✅ | ✅ 两个完整文件 | 3 行 OCID | 否 | ✅（`./oci-arm-catcher.sh targets/e2-micro.env`） |
| C. 写死在 Rust（`Target` enum） | ~30 | ✅ | ✅ | ✅ | **是** | ❌ 需另写 |
| D. B + 共享层（§6.7.4） | ~10 | ✅ | ✅ | ✅ | 否 | ✅ |

**推荐 B。** A 和 B 代码量都是 0，但 B 对「本机 / 部署，可能有多个抢机目标」这个场景更设得住，而且和「凭证已独立」的事实对齐。C 花的 30 行是最贵、收益最小的那一种。

> 注意：A（单个 `.env` 加 `SHAPE`）仍必须保留，因为它是 §2 那些改动的**验收前提**——`SHAPE` 和 `is_flex()` 是 B 方案里两个预设文件能生效的基础。B **不是 A 的替代，而是 A 之后的一层文件组织**。

---

## 6.8 成品稿：带免费额度备选值的 `.env.example`

> 这份就是要替换仓库 `.env.example` 的内容。注意所有备选值都在**注释里**，`.env` 解析器会全部忽略，只有第一条非注释的 `KEY=value` 生效。

```dotenv
# ─── 抢机目标配置 ────────────────────────────────────────────────────────────
# 复制成 .env 后按需取消注释：cp .env.example .env
# 优先级：命令行 flag > 环境变量 > 本文件
# 全部跑完后可用 `oci-arm-catcher discover` 自动填 OCID 那几项（只读，不创建任何东西）

# ── SHAPE：抢什么机型 ────────────────────────────────────────────────────────
# 免费可选值（二选一，额度互相独立，可以同时拥有）：
#   VM.Standard.E2.1.Micro   固定规格 x86_64，1/8 OCPU + 1 GB，每租户最多 2 台
#                            → 固定规格，**不填 OCPUS / MEMORY_GB**，填了也是 400
#   VM.Standard.A1.Flex      弹性规格 aarch64，免费合计 2 OCPU + 12 GB
#                            → 弹性规格，**必须**填 OCPUS / MEMORY_GB
# 判据：名字以 .Flex 结尾 = 弹性 = 要尺寸；否则 = 固定 = 不要尺寸。
SHAPE="VM.Standard.E2.1.Micro"
#SHAPE="VM.Standard.A1.Flex"

# 实例名（控制台显示名，随便写）
DISPLAY_NAME="e2-micro-1"

# ── OCPUS / MEMORY_GB：仅 Flex 机型需要 ──────────────────────────────────────
# 免费额度上限（2026-06-15 起）：合计 2 OCPU + 12 GB，可拆成 2 台 1C/6G。
# 超过额度 → LimitExceeded → 本工具立即熔断（不会无效重试）。
# 固定机型（E2.1.Micro）请把这两行**全部注释掉**。
OCPUS=2
MEMORY_GB=12
#OCPUS=1
#MEMORY_GB=6

# ── 凭据 / OCID ──────────────────────────────────────────────────────────────
# 这几项每人不同，没有可选值。`oci-arm-catcher discover > .env` 可自动填大部分。
COMPARTMENT_ID="ocid1.tenancy.oc1..xxxx"        # 根 compartment 就填 tenancy OCID
# 可用域：多数区域只有 AD-1。
# 多 AD 区域（法兰克福/凤凰城/阿什本）填下面的复数版可让每次重试换一个 AD，命中率×N。
# **但 E2.1.Micro 例外**：Oracle 文档明写它只能建在一个 AD，复数版对 E2 无效（其余 AD 永远没货）。
# 复数版存在时优先于单数版。
AVAILABILITY_DOMAIN="xxxx:XX-XXXXXXX-1-AD-1"
#AVAILABILITY_DOMAINS="xxxx:XX-XXXXXXX-1-AD-1,xxxx:XX-XXXXXXX-1-AD-2,xxxx:XX-XXXXXXX-1-AD-3"
# 必须是**允许公网 IP** 的 public subnet（discover 会帮你筛掉禁止的那批）
SUBNET_ID="ocid1.subnet.oc1..xxxx"
# 镜像必须与 SHAPE 架构一致，否则 400 InvalidParameter（本工具最易踩的坑）：
#   E2.1.Micro  → x86_64 (AMD) 镜像
#   A1.Flex     → aarch64 (ARM) 镜像
# 取镜像：oci-arm-catcher discover --shape VM.Standard.E2.1.Micro --os "Canonical Ubuntu"
IMAGE_ID="ocid1.image.oc1..xxxx"                 # 确认是 x86_64 那个
# 你的 SSH **公钥**（.pub 文件，不是私钥）。$HOME 会被自动展开。
SSH_KEY_FILE="$HOME/.ssh/id_ed25519.pub"

# ── 重试节奏 ─────────────────────────────────────────────────────────────────
# 秒。300（5 分钟）够礼貌也够快；60 以下容易吃到 429（本工具会退避，但没必要）
RETRY_INTERVAL=300
# 试 N 次后放弃；不填 = 一直抢。首次验证配置请设 1，见文档 §5。
#MAX_ATTEMPTS=1

# ── 块存储 ───────────────────────────────────────────────────────────────────
# 免费合计 200 GB（boot + block 共享）。留空 = 镜像默认约 50 GB。
# 2 台 E2 各 50 GB = 100 GB，安全。
#BOOT_VOLUME_GB=50

# ── 以下属于「不改也能跑」───────────
# OCI profile 名（~/.oci/config 里的段名）
#PROFILE="DEFAULT"
```

> 说明：`PROFILE` / `OCI_CONFIG_FILE` 现在是**只认 flag 和真环境变量**（`args.rs` 里 `CommonArgs` 的 `env=`，不从 `.env` 读）。若想让这两项也进 `.env`，需要 `CommonArgs` 额外查一次 `EnvFile`——约 5 行。**建议不做**：只有多租户人才需要，用 `--profile` 传更明确。

---

## 7. 明确不做的（评审时请反驳我，如果不同意）

| 不做 | 理由 |
|---|---|
| 引入 `.ini` / `.toml` 多 profile 配置 | 详见 §6.5。`.env` 选项注释化（0 行代码）已覆盖「更容易配置」的诉求；分段 `.ini` 会打断 `legacy` 的 `source` 路径、并与上游文档体系分叉。多目标用 `targets/*.env` + 一个 shell 循环（0 行代码）。`ponytail:` 若真需要分段，升级路径是 `load_env_file` 里按 `[name]` 切块（~15 行，不引新依赖）。 |
| 把 `PROFILE` / `OCI_CONFIG_FILE` 放进 `.env` | 只认 flag + 真环境变量是上游设计（`CommonArgs` 没有 `EnvFile` 访问权）。多租户人少，`--profile X` 更明确。改则 +5 行。 |
| 改名成 `target.ini` | 见 §6.5 末尾：`target.ini` **不在** `.gitignore` 的 `.env`/`*.env` 规则里，真实 OCID 有被 commit 的风险。除非同步改忽略规则，否则纯负收益。 |
| 同时改 Rust 和 Bash 两份实现 | 一件事两份维护。选 Rust（低内存、无 Python、能跑在 128 MB 的小机器上）。Bash 版留着当"5 分钟应急"。 |
| 改 `catcher.rs` | 已核对，无机型相关逻辑。强行改动=引入 bug。 |
| 加机型合法性白名单校验 | YAGNI。OCI 自己会在 400 上告诉我们，而 `MAX_ATTEMPTS=1` + §5 的验收流程已经覆盖这个误配置场景。 |
| 处理 `LimitExceeded` 后切换到另一机型 | 不在需求内。而且它本来就该熔断——说明你已经有 2 台了。 |

---

## 9. 自审（第二轮，已回填到上文）

结论：**可以推进**。核心路径（`shape_config` → `Option`、`SHAPE` 变量、`is_flex`）经逐行复核成立，`catcher.rs` 确认零改动。但发现 **3 个之前没照顾到的坑** 和 4 处可瘦身。

### 9.1 坑 A（会直接降低命中率）：多 AD 区域里 E2.1.Micro 只能建在**一个** AD

Oracle 官方文档（Always Free Resources）原文：
> In regions with multiple availability domains: You can create OCI Ampere A1 Compute instances in any availability domain, except South Korea North (Chuncheon). **Instances using the VM.Standard.E2.1.Micro shape can only be created in one availability domain.**

后果：法兰克福 / 阿什本 / 凤凰城这类三 AD 区域，`discover` 会打出 `AVAILABILITY_DOMAINS="AD-1,AD-2,AD-3"`，而轮换里至少两个 AD **永远** "Out of host capacity" —— 白白 2/3 的尝试，还把每个 AD 的间隔拉成 3×300s。这不是代码 bug，是 A1 的默认假设套到 E2 上不成立。

修法（已并入改动 6b）：`discover` 对非 Flex 机型只打 `AVAILABILITY_DOMAIN=`（第一个 AD）；`targets/e2-micro.env` 只填单数版。哪一个是"对的" AD Oracle 没说，控制台建一次实例试出来后写死。

### 9.2 坑 B（会让 `discover > .env` 流程静默出错）：输出里没有 `SHAPE=`

上游推荐流程是 `oci-arm-catcher discover > .env`。若用户 `--shape VM.Standard.E2.1.Micro discover > .env`，生成的 `.env` 里 `IMAGE_ID` 是 x86 的，却**没有 `SHAPE=` 行** → 跑起来默认 A1.Flex → ARM 形状配 x86 镜像 → `400 InvalidParameter` 熔断。错误信息不会告诉你为什么。

修法（已并入改动 6b）：`discover` 无条件打印 `SHAPE="..."`。一行。

### 9.3 坑 C（环境）：本机是 Windows，编译门槛比想的高

见 §6 更新：MSVC 工具链要先装 VS Build Tools（2–6 GB）；要部署到 Linux 则不能直接交叉编译，三条路（fork 上改 dist 配置走 Actions / WSL2 / VPS 上直接编 + swap）。

### 9.4 可瘦身（已回填）

| 原计划 | 改成 | 理由 |
|---|---|---|
| 加 `DEFAULT_SHAPE` 常量 | 删掉，直接用 `A1_FLEX` | 同一个值的别名，不是"配置" |
| `discover` 的 `--shape` 无 `env` | 加 `env = "SHAPE"` | `SHAPE=x oci-arm-catcher discover` 零成本可用 |
| §5 的验收命令 | 换成 `ci.yml` 实际跑的 4 条（含 `--locked`、`fmt --check`） | 之前是凭印象写的，现已核对 |

### 9.5 已核实、无需再担心的

- `ListImages` 的 `shape` 参数对任意 shape 名都合法（OCI SDK 文档：`shape: Shape name.`），`shape=VM.Standard.E2.1.Micro` 会正确筛出 x86 镜像。
- 上游 CI 已覆盖 `x86_64-pc-windows-msvc` 目标，Windows 编译本身没问题，只是要装 MSVC。
- TLS 根证书用的是 `webpki-roots`（编进二进制，`Cargo.lock` 已确认），**不依赖**系统的 `ca-certificates` —— 最小化 VPS/容器上也能跑。
- `update.rs` 只是查 GitHub 比版本号并打印提示，不会下载执行任何东西；fork 后最多打一行"有新版"，`OCI_ARM_CATCHER_NO_UPDATE_CHECK=1` 可关。
- `.gitignore` 的 `*.env` 已经覆盖 `targets/e2-micro.env`（§6.7.6 之前写成"必须加 `targets/`"是多余的，已改）。
- `classify()` 对 E2 同样适用：micro 的 "Out of host capacity" 也是 500 + 同一条消息。

### 9.6 仍需你确认的两个外部事实（代码外）

1. **"固定规格带 `shapeConfig` 必 400"** 这条来自你朋友的描述，Oracle API 文档只写了 `shapeConfig` 是可选字段、没明说对固定规格会拒。我没法在不消耗额度的情况下验证。但**不影响方案**：去掉是对的 —— 若 OCI 拒，去掉是必须；若 OCI 容忍，去掉也是更干净的请求。首次 `--max-attempts 1` 会立刻见分晓。
2. **你的主区域是单 AD 还是多 AD** 决定 9.1 对你是否生效。单 AD 区域（如新加坡、东京、首尔大部分）不受影响。

---

## 8. 一句话风险摘要（给评审）

0. **多 AD 区域 E2 只能建在一个 AD**（§9.1）：`discover` 要对非 Flex 机型只打单个 `AVAILABILITY_DOMAIN`，否则 2/3 的尝试永远没货。**这是原方案最大的遗漏。**
1. **配置形态**（§6.5 + §6.7）：建议采纳 =「变量注释里附免费额度备选值」（0 行代码，§6.8 成品稿）+「`targets/*.env` 两文件预设」（0 行代码，§6.7.3）。**不建议**写死在 Rust（~30 行，改预设要重编译，且需另写 legacy 逻辑）或分段 `.ini`（~15 行 + shim）。
2. **`shape_config` 的 `Option` 化会连带 4 个文件**（含 3 处测试），漏改则编译失败——这是好事，编译器会拦。
3. **`IMAGE_ID` 架构错 / `discover` 输出丢 `SHAPE`**（§9.2）是两个"不报编译错、只在运行时 400 熔断"的坑。必须用 §3.3 的方式取镜像，首次跑强制 `--max-attempts 1`。
4. **默认值保持 A1**，所以改完不设置 `SHAPE` 的老用户行为完全不变。
5. **本机是 Windows，编译要先装 VS Build Tools**（§6/§9.3）；部署到 Linux 需走 Actions / WSL2 / VPS 直编三条路之一。
