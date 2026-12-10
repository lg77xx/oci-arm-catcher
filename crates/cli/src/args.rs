//! Command-line arguments.
//!
//! Every launch setting can come from a flag, an environment variable, or the `.env` file the
//! shell scripts use — in that order of precedence — so an existing `.env` keeps working.

use std::path::PathBuf;

use clap::{Args as ClapArgs, Parser, Subcommand};

/// oci-free-catcher: grab Oracle Cloud Always Free capacity the moment it appears.
///
/// Retries LaunchInstance until OCI stops answering "Out of host capacity", then launches your
/// instance and notifies you. Supports A1.Flex (ARM) and E2.1.Micro (x86). No OCI CLI, no Python.
/// Forked from oci-arm-catcher (deeplabua).
#[derive(Debug, Parser)]
#[command(name = "oci-free-catcher", version)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub launch: LaunchArgs,

    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Retry launching until capacity appears (the default).
    Run(LaunchArgs),
    /// Check that your OCI config and API key work (read-only).
    Check,
    /// Print the OCIDs you need, as lines ready to paste into .env (read-only).
    Discover(DiscoverArgs),
}

/// Where credentials and settings come from.
#[derive(Debug, Clone, ClapArgs)]
pub struct CommonArgs {
    /// Settings file in KEY=value form [default: ./.env if present].
    #[arg(long, global = true, env = "OCI_FREE_CATCHER_ENV", value_name = "FILE")]
    pub env_file: Option<PathBuf>,

    /// OCI config file [default: ~/.oci/config].
    #[arg(long, global = true, env = "OCI_CONFIG_FILE", value_name = "FILE")]
    pub oci_config: Option<PathBuf>,

    /// Profile in the OCI config file.
    #[arg(
        long,
        global = true,
        env = "OCI_CLI_PROFILE",
        default_value = "DEFAULT"
    )]
    pub profile: String,
}

impl LaunchArgs {
    /// `run`'s options, each one not given after `run` taken from `before` — the options given
    /// before the subcommand (`oci-free-catcher --ocpus 2 run`).
    pub fn or(&self, before: &LaunchArgs) -> LaunchArgs {
        LaunchArgs {
            compartment_id: self
                .compartment_id
                .clone()
                .or_else(|| before.compartment_id.clone()),
            availability_domains: self
                .availability_domains
                .clone()
                .or_else(|| before.availability_domains.clone()),
            subnet_id: self.subnet_id.clone().or_else(|| before.subnet_id.clone()),
            image_id: self.image_id.clone().or_else(|| before.image_id.clone()),
            ssh_key_file: self
                .ssh_key_file
                .clone()
                .or_else(|| before.ssh_key_file.clone()),
            ocpus: self.ocpus.or(before.ocpus),
            memory_gb: self.memory_gb.or(before.memory_gb),
            shape: self.shape.clone().or_else(|| before.shape.clone()),
            display_name: self
                .display_name
                .clone()
                .or_else(|| before.display_name.clone()),
            boot_volume_gb: self.boot_volume_gb.or(before.boot_volume_gb),
            retry_interval: self.retry_interval.or(before.retry_interval),
            max_attempts: self.max_attempts.or(before.max_attempts),
            count: self.count.or(before.count),
        }
    }
}

/// What to launch. Each flag falls back to the variable of the same name in .env.
#[derive(Debug, Clone, Default, ClapArgs)]
pub struct LaunchArgs {
    /// Compartment OCID (the tenancy OCID works).
    #[arg(long, env = "COMPARTMENT_ID", value_name = "OCID")]
    pub compartment_id: Option<String>,

    /// Availability domain(s); comma-separated to rotate one per attempt.
    #[arg(long, env = "AVAILABILITY_DOMAINS", value_name = "AD[,AD...]")]
    pub availability_domains: Option<String>,

    /// Subnet OCID (public, if you want a public IP).
    #[arg(long, env = "SUBNET_ID", value_name = "OCID")]
    pub subnet_id: Option<String>,

    /// Image OCID matching the selected shape's architecture.
    #[arg(long, env = "IMAGE_ID", value_name = "OCID")]
    pub image_id: Option<String>,

    /// SSH public key file (.pub).
    #[arg(long, env = "SSH_KEY_FILE", value_name = "FILE")]
    pub ssh_key_file: Option<String>,

    /// OCPUs (Flex shapes only). Always Free A1.Flex: 2 in total.
    #[arg(long, env = "OCPUS")]
    pub ocpus: Option<f32>,

    /// Memory in GB (Flex shapes only). Always Free A1.Flex: 12 in total.
    #[arg(long, env = "MEMORY_GB")]
    pub memory_gb: Option<f32>,

    /// Shape to launch. Fixed shapes (e.g. VM.Standard.E2.1.Micro) ignore OCPUS/MEMORY_GB.
    #[arg(long, env = "SHAPE", value_name = "NAME")]
    pub shape: Option<String>,

    /// Instance name in the console [default: arm-free-1 / e2-micro-1 by shape].
    #[arg(long, env = "DISPLAY_NAME")]
    pub display_name: Option<String>,

    /// Boot volume size in GB [default: Oracle's, 50].
    #[arg(long, env = "BOOT_VOLUME_GB", value_name = "GB")]
    pub boot_volume_gb: Option<u64>,

    /// Seconds between attempts [default: 300].
    #[arg(long, env = "RETRY_INTERVAL", value_name = "SECONDS")]
    pub retry_interval: Option<u64>,

    /// Give up after this many attempts [default: never].
    #[arg(long, env = "MAX_ATTEMPTS", value_name = "N")]
    pub max_attempts: Option<u64>,

    /// How many instances to end up with. Each extra one gets `-2`, `-3`... appended to
    /// DISPLAY_NAME. Free allowance: E2.1.Micro up to 2; A1.Flex as many as OCPUS/MEMORY_GB
    /// fit in 2 OCPU / 12 GB total. [default: 1]
    #[arg(long, env = "COUNT", value_name = "N")]
    pub count: Option<u32>,
}

#[derive(Debug, Clone, ClapArgs)]
pub struct DiscoverArgs {
    /// Operating system to find the latest image for.
    #[arg(long, default_value = "Canonical Ubuntu")]
    pub os: String,

    /// Shape to find an image for [default: SHAPE in .env, else VM.Standard.A1.Flex].
    #[arg(long, env = "SHAPE", value_name = "NAME")]
    pub shape: Option<String>,

    /// Compartment to look in [default: COMPARTMENT_ID, else the tenancy].
    #[arg(long, value_name = "OCID")]
    pub compartment_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_options_go_before_or_after_the_subcommand() {
        for argv in [
            ["oci-free-catcher", "--profile", "OTHER", "check"],
            ["oci-free-catcher", "check", "--profile", "OTHER"],
        ] {
            let args = Args::try_parse_from(argv).unwrap();
            assert!(matches!(args.command, Some(Command::Check)));
            assert_eq!(args.common.profile, "OTHER");
        }
    }

    #[test]
    fn launch_options_before_run_are_kept() {
        let args = Args::try_parse_from([
            "oci-free-catcher",
            "--ocpus",
            "2",
            "run",
            "--memory-gb",
            "12",
        ])
        .unwrap();
        let Some(Command::Run(after)) = &args.command else {
            panic!("{args:?}")
        };
        let launch = after.or(&args.launch);
        assert_eq!((launch.ocpus, launch.memory_gb), (Some(2.0), Some(12.0)));
        // After `run` wins.
        let args =
            Args::try_parse_from(["oci-free-catcher", "--ocpus", "2", "run", "--ocpus", "4"])
                .unwrap();
        let Some(Command::Run(after)) = &args.command else {
            panic!("{args:?}")
        };
        assert_eq!(after.or(&args.launch).ocpus, Some(4.0));
    }
}
