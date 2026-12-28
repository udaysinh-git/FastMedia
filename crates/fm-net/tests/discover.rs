//! A copyparty that `.github/servers.sh` has started announces itself in the network of the runner.
#![cfg(feature = "copyparty")]

mod common;

use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use fm_config::Protocol;
use fm_net::Finder;

use common::setting;

#[test]
fn a_copyparty_in_the_network_is_found_and_leaves() {
    let Some(stop) = setting("FM_TEST_ANNOUNCED") else {
        return;
    };
    let (tell, inbox) = channel();
    let start = Instant::now();
    let _finder = Finder::start(true, move |found| {
        // The test may have ended.
        let _ = tell.send(found);
    })
    .expect("no network");
    let mut limit = start + Duration::from_secs(5);
    let mut is_there = false;
    loop {
        let left = limit.saturating_duration_since(Instant::now());
        let found = inbox.recv_timeout(left).expect("too late");
        let party = found.iter().find(|one| one.name == "fm-party");
        match party {
            Some(party) if !is_there => {
                assert_eq!((party.protocol, party.port), (Protocol::Copyparty, 3929));
                is_there = true;
                // It says goodbye when it is asked to end.
                let status = std::process::Command::new("kill").arg(&stop).status();
                assert!(status.is_ok_and(|status| status.success()));
                limit = Instant::now() + Duration::from_secs(20);
            }
            None if is_there => return,
            _ => {}
        }
    }
}
