//! The retry loop: launch, and on a "come back later" answer wait and try again.

use std::time::Duration;

use crate::api::{Api as _, Instance, LaunchDetails};
use oci_request_signer::Client;
use oci_request_signer::{Error, Result};

/// Why an attempt is worth repeating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryReason {
    /// "Out of host capacity" — the reason this tool exists.
    OutOfCapacity,
    /// HTTP 429.
    Throttled,
    /// Any other 5xx.
    ServerError,
    /// No answer at all. The request may or may not have reached OCI.
    Network,
}

/// Decide whether `error` is worth retrying. `None` means stop.
///
/// The status code does the work: 4xx means the request itself is wrong (bad OCID, auth,
/// `LimitExceeded`) and will be just as wrong next time, while 5xx, 429 and network errors are
/// OCI's side and pass. The one exception is a capacity message on a 4xx, which OCI has used.
pub fn classify(error: &Error) -> Option<RetryReason> {
    match error {
        Error::Transport(_) => Some(RetryReason::Network),
        Error::Api(api) => {
            let message = api.message.to_ascii_lowercase();
            if message.contains("out of host capacity") || message.contains("out of capacity") {
                Some(RetryReason::OutOfCapacity)
            } else if api.status == 429 {
                Some(RetryReason::Throttled)
            } else if api.status >= 500 {
                Some(RetryReason::ServerError)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Something that can launch an instance — the OCI client, or a fake in tests.
pub trait Launcher {
    /// One `LaunchInstance` call.
    fn launch(&self, details: &LaunchDetails, retry_token: &str) -> Result<Instance>;
}

impl Launcher for Client {
    fn launch(&self, details: &LaunchDetails, retry_token: &str) -> Result<Instance> {
        self.launch_instance(details, retry_token)
    }
}

/// What to launch and how patiently.
#[derive(Debug, Clone)]
pub struct Plan {
    /// Launch request; its availability domain is overwritten from `availability_domains`.
    pub details: LaunchDetails,
    /// Availability domains to rotate through, one per attempt.
    pub availability_domains: Vec<String>,
    /// Wait between attempts.
    pub interval: Duration,
    /// Give up after this many attempts; `None` keeps going.
    pub max_attempts: Option<u64>,
    /// How many instances to end up with; `1` is the classic single hunt. After each success
    /// `details.display_name` gets `-2`, `-3`, ... appended and the hunt continues. When
    /// `count > 1`, `LimitExceeded` after at least one success is a normal end, not an error.
    pub count: u32,
}

/// Progress, for the caller to display.
#[derive(Debug)]
pub enum Event<'a> {
    /// About to call `LaunchInstance`.
    Attempt {
        /// 1-based attempt number.
        number: u64,
        /// Availability domain of this attempt.
        availability_domain: &'a str,
    },
    /// The attempt failed but will be retried after `wait`.
    Retrying {
        /// The error OCI (or the network) gave.
        error: &'a Error,
        /// Why it is retryable.
        reason: RetryReason,
        /// How long until the next attempt.
        wait: Duration,
    },
    /// An instance was created; the hunt may continue for more.
    Caught {
        /// 1-based: how many instances exist so far.
        number: usize,
        /// The instance just created.
        instance: &'a Instance,
    },
    /// Pausing before the next attempt after a success (nothing to report but the wait).
    Waiting {
        /// How long until the next attempt.
        wait: Duration,
    },
}

/// What the loop needs from the outside world, so tests can run it instantly.
pub trait Environment {
    /// Report progress.
    fn event(&mut self, event: Event<'_>);
    /// Wait between attempts.
    fn sleep(&mut self, duration: Duration);
    /// A fresh `opc-retry-token`.
    fn new_token(&mut self) -> String;
}

/// Launch until `count` instances exist, a fatal error comes back, or `max_attempts` runs out.
///
/// The returned instances are in the order they were created. At most `max_attempts` calls
/// are made in total, successes included.
pub fn run(
    launcher: &impl Launcher,
    plan: &Plan,
    env: &mut impl Environment,
) -> Result<Vec<Instance>> {
    assert!(
        !plan.availability_domains.is_empty(),
        "a plan needs at least one availability domain"
    );
    assert!(plan.count >= 1, "a plan needs a count of at least 1");
    let base_name = plan.details.display_name.clone();
    let mut caught = Vec::new();
    let mut details = plan.details.clone();
    let mut ad_index = 0;
    let mut token = env.new_token();
    let mut attempt = 0;

    loop {
        attempt += 1;
        details
            .availability_domain
            .clone_from(&plan.availability_domains[ad_index]);
        env.event(Event::Attempt {
            number: attempt,
            availability_domain: &details.availability_domain,
        });

        let error = match launcher.launch(&details, &token) {
            Ok(instance) => {
                caught.push(instance);
                env.event(Event::Caught {
                    number: caught.len(),
                    instance: caught.last().expect("just pushed"),
                });
                if caught.len() >= plan.count as usize {
                    return Ok(caught);
                }
                details.display_name = format!("{base_name}-{}", caught.len() + 1);
                ad_index = (ad_index + 1) % plan.availability_domains.len();
                token = env.new_token();
                // Politeness applies between successes too: never hammer after a win.
                env.event(Event::Waiting {
                    wait: plan.interval,
                });
                env.sleep(plan.interval);
                continue;
            }
            Err(error) => error,
        };
        let Some(reason) = classify(&error) else {
            // Hunting a second instance and told the quota is full: done, not failed.
            if !caught.is_empty() && is_limit_exceeded(&error) {
                return Ok(caught);
            }
            return Err(error);
        };
        if plan.max_attempts.is_some_and(|max| attempt >= max) {
            return Err(error);
        }

        // After a network error the launch may have gone through without us hearing back.
        // Resending the identical request with the same token lets OCI hand back that
        // instance instead of creating a second one. Anything else got a definite "no", so
        // move on to the next AD with a new token.
        if reason != RetryReason::Network {
            ad_index = (ad_index + 1) % plan.availability_domains.len();
            token = env.new_token();
        }

        env.event(Event::Retrying {
            error: &error,
            reason,
            wait: plan.interval,
        });
        env.sleep(plan.interval);
    }
}

fn is_limit_exceeded(error: &Error) -> bool {
    matches!(error, Error::Api(api) if api.code == "LimitExceeded")
}

/// A random `opc-retry-token`.
pub fn random_token() -> String {
    use ring::rand::{SecureRandom as _, SystemRandom};
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the OS random source is available");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, VecDeque};

    use super::*;
    use crate::api::{A1_FLEX, ShapeConfig, SourceDetails, VnicDetails};
    use oci_request_signer::ApiError;

    fn api(status: u16, code: &str, message: &str) -> Error {
        Error::Api(ApiError::new(status, code, message))
    }

    fn capacity() -> Error {
        api(500, "InternalError", "Out of host capacity.")
    }

    fn instance() -> Instance {
        Instance {
            id: "ocid1.instance.oc1..caught".into(),
            display_name: None,
            lifecycle_state: Some("PROVISIONING".into()),
            region: None,
        }
    }

    /// Replays scripted results and records what it was asked.
    struct FakeLauncher {
        results: RefCell<VecDeque<Result<Instance>>>,
        calls: RefCell<Vec<Call>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Call {
        ad: String,
        name: String,
        token: String,
    }

    impl FakeLauncher {
        fn new(results: Vec<Result<Instance>>) -> Self {
            Self {
                results: RefCell::new(results.into()),
                calls: RefCell::default(),
            }
        }
    }

    impl Launcher for FakeLauncher {
        fn launch(&self, details: &LaunchDetails, token: &str) -> Result<Instance> {
            self.calls.borrow_mut().push(Call {
                ad: details.availability_domain.clone(),
                name: details.display_name.clone(),
                token: token.to_owned(),
            });
            self.results
                .borrow_mut()
                .pop_front()
                .expect("unscripted call")
        }
    }

    #[derive(Default)]
    struct FakeEnv {
        sleeps: Vec<Duration>,
        tokens: u32,
    }

    impl Environment for FakeEnv {
        fn event(&mut self, _: Event<'_>) {}
        fn sleep(&mut self, d: Duration) {
            self.sleeps.push(d);
        }
        fn new_token(&mut self) -> String {
            self.tokens += 1;
            format!("t{}", self.tokens)
        }
    }

    fn plan(ads: &[&str]) -> Plan {
        Plan {
            details: LaunchDetails {
                availability_domain: String::new(),
                compartment_id: "c".into(),
                display_name: "d".into(),
                shape: A1_FLEX.into(),
                shape_config: Some(ShapeConfig {
                    ocpus: 2.0,
                    memory_in_gbs: 12.0,
                }),
                source_details: SourceDetails {
                    source_type: "image".into(),
                    image_id: "i".into(),
                    boot_volume_size_in_gbs: None,
                },
                create_vnic_details: VnicDetails {
                    subnet_id: "s".into(),
                    assign_public_ip: true,
                },
                metadata: BTreeMap::new(),
            },
            availability_domains: ads.iter().map(|s| s.to_string()).collect(),
            interval: Duration::from_secs(300),
            max_attempts: None,
            count: 1,
        }
    }

    #[test]
    fn classifies_by_status() {
        assert_eq!(classify(&capacity()), Some(RetryReason::OutOfCapacity));
        assert_eq!(
            classify(&api(400, "InvalidParameter", "Out of capacity for shape")),
            Some(RetryReason::OutOfCapacity)
        );
        assert_eq!(
            classify(&api(429, "TooManyRequests", "slow down")),
            Some(RetryReason::Throttled)
        );
        assert_eq!(
            classify(&api(502, "Http502", "<html>")),
            Some(RetryReason::ServerError)
        );
        assert_eq!(
            classify(&Error::Transport("reset".into())),
            Some(RetryReason::Network)
        );
        for fatal in [
            api(400, "LimitExceeded", "standard-a1-core-count"),
            api(401, "NotAuthenticated", "bad signature"),
            api(404, "NotAuthorizedOrNotFound", "nope"),
            api(400, "InvalidParameter", "bad image"),
        ] {
            assert_eq!(classify(&fatal), None, "{fatal}");
        }
    }

    #[test]
    fn retries_capacity_errors_rotating_ads_until_success() {
        let launcher = FakeLauncher::new(vec![Err(capacity()), Err(capacity()), Ok(instance())]);
        let mut env = FakeEnv::default();
        let got = run(&launcher, &plan(&["AD-1", "AD-2"]), &mut env).unwrap();

        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "ocid1.instance.oc1..caught");
        let calls = launcher.calls.borrow();
        let ads: Vec<_> = calls.iter().map(|c| c.ad.as_str()).collect();
        assert_eq!(ads, ["AD-1", "AD-2", "AD-1"]);
        let tokens: Vec<_> = calls.iter().map(|c| c.token.as_str()).collect();
        assert_eq!(tokens, ["t1", "t2", "t3"]);
        assert_eq!(env.sleeps, [Duration::from_secs(300); 2]);
    }

    #[test]
    fn network_errors_resend_the_same_request() {
        let launcher = FakeLauncher::new(vec![
            Err(Error::Transport("timed out".into())),
            Ok(instance()),
        ]);
        run(&launcher, &plan(&["AD-1", "AD-2"]), &mut FakeEnv::default()).unwrap();
        let calls = launcher.calls.borrow();
        assert_eq!(calls[0].ad, calls[1].ad, "same AD");
        assert_eq!(calls[0].token, calls[1].token, "same retry token");
    }

    #[test]
    fn stops_on_fatal_errors() {
        let launcher = FakeLauncher::new(vec![
            Err(capacity()),
            Err(api(400, "LimitExceeded", "too many cores")),
        ]);
        let mut env = FakeEnv::default();
        let err = run(&launcher, &plan(&["AD-1"]), &mut env).unwrap_err();
        assert!(err.to_string().contains("LimitExceeded"));
        assert_eq!(env.sleeps.len(), 1);
    }

    #[test]
    fn honours_max_attempts() {
        let launcher = FakeLauncher::new(vec![Err(capacity()), Err(capacity())]);
        let mut p = plan(&["AD-1"]);
        p.max_attempts = Some(2);
        let mut env = FakeEnv::default();
        let err = run(&launcher, &p, &mut env).unwrap_err();
        assert!(matches!(err, Error::Api(_)));
        assert_eq!(launcher.calls.borrow().len(), 2);
        assert_eq!(env.sleeps.len(), 1);
    }

    #[test]
    fn count_two_keeps_going_with_a_suffixed_name_and_new_token() {
        let launcher = FakeLauncher::new(vec![
            Err(capacity()),
            Ok(Instance {
                id: "ocid1.instance.oc1..first".into(),
                ..instance()
            }),
            Err(capacity()),
            Ok(Instance {
                id: "ocid1.instance.oc1..second".into(),
                ..instance()
            }),
        ]);
        let mut env = FakeEnv::default();
        let mut p = plan(&["AD-1"]);
        p.count = 2;
        let got = run(&launcher, &p, &mut env).unwrap();

        assert_eq!(
            ids(&got),
            ["ocid1.instance.oc1..first", "ocid1.instance.oc1..second"]
        );
        let calls = launcher.calls.borrow();
        let names: Vec<_> = calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["d", "d", "d-2", "d-2"]);
        assert_ne!(
            calls[1].token, calls[2].token,
            "a fresh token for the second instance"
        );
        // Polite wait after the first success, before asking for the second.
        assert_eq!(env.sleeps.len(), 3);
    }

    #[test]
    fn count_two_treats_limit_exceeded_after_a_success_as_done() {
        let launcher = FakeLauncher::new(vec![
            Ok(instance()),
            Err(api(400, "LimitExceeded", "standard-a1-core-count")),
        ]);
        let mut p = plan(&["AD-1"]);
        p.count = 2;
        let got = run(&launcher, &p, &mut FakeEnv::default()).unwrap();
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn limit_exceeded_before_any_success_is_still_an_error() {
        let launcher = FakeLauncher::new(vec![Err(api(
            400,
            "LimitExceeded",
            "standard-a1-core-count",
        ))]);
        let mut p = plan(&["AD-1"]);
        p.count = 2;
        assert!(run(&launcher, &p, &mut FakeEnv::default()).is_err());
    }

    fn ids(instances: &[Instance]) -> Vec<&str> {
        instances.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn random_tokens_differ() {
        let a = random_token();
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_token());
    }
}
