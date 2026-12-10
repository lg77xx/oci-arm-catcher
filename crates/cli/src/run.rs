//! The subcommands.

use std::time::Duration;

use anyhow::Result;
use oci_free_catcher_core::{A1_FLEX, Api as _, Client, Error, catcher, is_flex};
use oci_free_catcher_core::{DEFAULT_PROFILE, Profile};

use crate::args::{Args, Command, CommonArgs, DiscoverArgs, LaunchArgs};
use crate::exit::UsageError;
use crate::notify::Notifier;
use crate::settings::{self, EnvFile};
use crate::ui::{self, Console};
use crate::update::UpdateCheck;

pub fn run(args: &Args, update: &mut UpdateCheck) -> Result<()> {
    let (env_path, env_file) = settings::load_env_file(&args.common)?;
    let env_path = env_path.as_deref();
    match &args.command {
        None => catch(&args.launch, &args.common, &env_file, env_path, update),
        Some(Command::Run(launch)) => catch(
            &launch.or(&args.launch),
            &args.common,
            &env_file,
            env_path,
            update,
        ),
        Some(Command::Check) => check(&args.common),
        Some(Command::Discover(discover)) => self::discover(discover, &args.common, &env_file),
    }
}

fn client(common: &CommonArgs) -> Result<Client> {
    let path = match &common.oci_config {
        Some(path) => path.clone(),
        None => Profile::default_path()
            .ok_or_else(|| UsageError::new("cannot find your home directory; pass --oci-config"))?,
    };
    let profile = Profile::load(&path, &common.profile).map_err(usage_if_local)?;
    oci_free_catcher_core::connect(&profile).map_err(usage_if_local)
}

/// A broken config file or key is the user's to fix, like a bad flag.
fn usage_if_local(error: Error) -> anyhow::Error {
    match error {
        Error::Config { .. } | Error::Key { .. } => UsageError::new(error.to_string()).into(),
        other => other.into(),
    }
}

fn catch(
    launch: &LaunchArgs,
    common: &CommonArgs,
    env_file: &EnvFile,
    env_path: Option<&std::path::Path>,
    update: &mut UpdateCheck,
) -> Result<()> {
    let plan = settings::plan(launch, env_file)?;
    let client = client(common)?;

    println!(
        "{}",
        ui::dim(&format!(
            "=== oci-free-catcher {} ===",
            env!("CARGO_PKG_VERSION")
        ))
    );
    if let Some(path) = env_path {
        println!("{}", ui::dim(&format!("Settings: {}", path.display())));
    }
    if common.profile != DEFAULT_PROFILE {
        println!("{}", ui::dim(&format!("Profile: {}", common.profile)));
    }
    let d = &plan.details;
    match &d.shape_config {
        Some(size) => println!(
            "Region: {}  |  {}  |  OCPU: {}  |  RAM: {} GB",
            client.region(),
            d.shape,
            size.ocpus,
            size.memory_in_gbs
        ),
        None => println!("Region: {}  |  {}  |  fixed size", client.region(), d.shape),
    }
    if let Some(gb) = d.source_details.boot_volume_size_in_gbs {
        println!("Boot volume: {gb} GB");
    }
    let ads = format!(
        "Availability domain{}: {}",
        if plan.availability_domains.len() > 1 {
            "s (rotating)"
        } else {
            ""
        },
        plan.availability_domains.join(", ")
    );
    println!("{}", ui::dim(&ads));
    // Best effort: a policy that hides region subscriptions must not stop the hunt.
    if let Ok(Some(home)) = client.home_region()
        && home != client.region()
    {
        println!("{}", ui::yellow(&not_home_region(client.region(), &home)));
    }
    println!(
        "{}\n",
        ui::dim(&format!("Retry interval: {}s", plan.interval.as_secs()))
    );
    // A hunt can run for days; say it now rather than when it ends.
    update.report(Duration::from_millis(1500));

    let notifier = Notifier::from_env(env_file);
    match catcher::run(&client, &plan, &mut Console::new()) {
        Ok(instances) => {
            println!();
            let mut lines = Vec::new();
            for instance in &instances {
                let state = instance.lifecycle_state.as_deref().unwrap_or("unknown");
                let console = format!(
                    "https://cloud.oracle.com/compute/instances/{}?region={}",
                    instance.id,
                    client.region()
                );
                println!(
                    "{}",
                    ui::green(&format!("✓ {} is created ({state})", instance.id))
                );
                println!("Console: {console}");
                let name = instance.display_name.as_deref().unwrap_or("unnamed");
                lines.push(format!(
                    "{name}: {} ({state})
{console}",
                    instance.id
                ));
            }
            let message = if instances.len() == 1 {
                format!("SUCCESS! Instance created: {}", instances[0].id)
            } else {
                format!("SUCCESS! {} instances created", instances.len())
            };
            ui::notify(&message);
            if let Some(notifier) = &notifier {
                let title = if instances.len() == 1 {
                    "Oracle instance created"
                } else {
                    "Oracle instances created"
                };
                // The first instance keeps DISPLAY_NAME as is; later ones are `-2`, `-3`, ...
                let text = format!(
                    "{} \u{00d7}{}  {}\n\n{}",
                    d.display_name,
                    instances.len(),
                    d.shape,
                    lines.join("\n\n")
                );
                report_send(notifier.send(title, &text));
            }
            Ok(())
        }
        Err(error) => {
            ui::notify(&format!("Stopped: {error}"));
            if let Some(notifier) = &notifier {
                let text = format!("{}\n{}", d.shape, error);
                report_send(notifier.send("Hunt stopped", &text));
            }
            Err(match hint_for(&error) {
                Some(hint) => anyhow::anyhow!("{error}\n\nhint: {hint}"),
                None => error.into(),
            })
        }
    }
}

/// A webhook that fails must not fail the hunt — the instance may already exist.
fn report_send(result: Result<(), String>) {
    match result {
        Ok(()) => println!("{}", ui::dim("Notification sent.")),
        Err(e) => eprintln!("warning: webhook notification failed: {e}"),
    }
}

/// A next step for the errors people actually hit.
fn hint_for(error: &Error) -> Option<&'static str> {
    let Error::Api(api) = error else {
        return None;
    };
    Some(match (api.status, api.code.as_str()) {
        (_, "LimitExceeded") => {
            "You are over your Always Free allowance for this shape. \
             A1.Flex: 2 OCPU / 12 GB total. E2.1.Micro: up to 2 instances. \
             Lower OCPUS / MEMORY_GB or remove existing instances."
        }
        (401, _) => {
            "Authentication failed. Make sure the key's fingerprint in ~/.oci/config matches \
             the API key uploaded in the console, and that `region` is a region your tenancy \
             is subscribed to (normally your home region) — OCI answers 401 for any other."
        }
        (404, _) => {
            "An OCID was not found or you lack access. Check that COMPARTMENT_ID, SUBNET_ID and \
             IMAGE_ID are from the same region as your profile."
        }
        _ => return None,
    })
}

fn check(common: &CommonArgs) -> Result<()> {
    let client = client(common)?;
    let ads = client
        .availability_domains()
        .map_err(|error| match &error {
            Error::Api(api) if api.status == 401 => {
                anyhow::anyhow!("{error}\n\nhint: {}", hint_for(&error).unwrap_or_default())
            }
            _ => anyhow::Error::from(error).context("signed request to OCI failed"),
        })?;
    println!(
        "OK: authenticated to {} as tenancy {}",
        client.region(),
        client.tenancy()
    );
    match client.home_region().ok().flatten() {
        Some(home) if home == client.region() => {
            println!("  home region: {home} (Always Free applies here)")
        }
        Some(home) => println!("{}", ui::yellow(&not_home_region(client.region(), &home))),
        None => {}
    }
    for ad in ads {
        println!("  availability domain: {}", ad.name);
    }
    Ok(())
}

/// Always Free instances can only be created in the tenancy's home region.
fn not_home_region(region: &str, home: &str) -> String {
    format!(
        "warning: {region} is not your home region ({home}). Always Free instances can only be \
         created in the home region; set region={home} in ~/.oci/config or pick another --profile."
    )
}

fn discover(args: &DiscoverArgs, common: &CommonArgs, env_file: &EnvFile) -> Result<()> {
    let client = client(common)?;
    let compartment = args
        .compartment_id
        .clone()
        .or_else(|| env_file.get("COMPARTMENT_ID").cloned())
        .unwrap_or_else(|| client.tenancy().to_owned());
    let shape = args
        .shape
        .clone()
        .or_else(|| env_file.get("SHAPE").cloned())
        .unwrap_or_else(|| A1_FLEX.to_owned());

    println!(
        "# Region: {} — paste what you need into .env\n",
        client.region()
    );
    println!("SHAPE=\"{shape}\"");
    println!("COMPARTMENT_ID=\"{compartment}\"");

    let ads = client.availability_domains()?;
    let names: Vec<_> = ads.iter().map(|ad| ad.name.as_str()).collect();
    // E2.1.Micro is limited to a single AD in multi-AD regions (Oracle docs), so
    // rotating across all ADs would waste attempts. A1.Flex can use any AD.
    if names.len() > 1 && is_flex(&shape) {
        println!("AVAILABILITY_DOMAINS=\"{}\"", names.join(","));
    } else if let Some(ad) = names.first() {
        println!("AVAILABILITY_DOMAIN=\"{ad}\"");
        if names.len() > 1 {
            println!(
                "# Note: {shape} can only be created in one AD in multi-AD regions; \
                 verify this AD has the \"Always Free Eligible\" label in the console."
            );
        }
    }

    let subnets = client.subnets(&compartment)?;
    let public: Vec<_> = subnets
        .iter()
        .filter(|s| s.prohibit_public_ip_on_vnic != Some(true))
        .collect();
    match public.as_slice() {
        [] => println!(
            "# No public subnet in this compartment. Create a VCN with the console's \
             \"VCN Wizard\" (Internet connectivity), then run discover again."
        ),
        [only] => println!("SUBNET_ID=\"{}\"", only.id),
        many => {
            println!("# Public subnets (pick one):");
            for (i, s) in many.iter().enumerate() {
                let line = format!("SUBNET_ID=\"{}\"", s.id);
                let name = s.display_name.as_deref().unwrap_or("");
                let cidr = s.cidr_block.as_deref().unwrap_or("");
                if i == 0 {
                    println!("{line}  # {name} {cidr}");
                } else {
                    println!("# {line}  # {name} {cidr}");
                }
            }
        }
    }

    let images = client.shape_images(&compartment, &args.os, &shape)?;
    match images.first() {
        Some(image) => println!(
            "IMAGE_ID=\"{}\"  # {}",
            image.id,
            image.display_name.as_deref().unwrap_or(&args.os)
        ),
        None => println!(
            "# No image for shape {} and \"{}\"; try --os \"Oracle Linux\"",
            shape, args.os
        ),
    }

    for key in ["id_ed25519.pub", "id_rsa.pub"] {
        let path = oci_free_catcher_core::expand_home(&format!("~/.ssh/{key}"));
        if path.is_file() {
            // $HOME keeps the line portable; .env parsing expands it.
            println!("SSH_KEY_FILE=\"$HOME/.ssh/{key}\"");
            break;
        }
    }
    if is_flex(&shape) {
        println!("OCPUS=2\nMEMORY_GB=12");
    } else {
        println!("# OCPUS/MEMORY_GB not needed for fixed shapes like {shape}");
    }
    Ok(())
}
