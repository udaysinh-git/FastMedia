use std::path::PathBuf;
use std::sync::mpsc::RecvTimeoutError;

use super::*;

/// Far more than anything here takes.
const LONG: Duration = Duration::from_secs(10);

fn channel_in(folder: &tempfile::TempDir) -> Channel {
    Channel::new(folder.path()).unwrap()
}

fn request(name: &str) -> Request {
    let file = std::path::absolute(name).unwrap();
    Request::new(vec![file], false)
}

fn owner(channel: &Channel) -> Owner {
    match claim(channel, &Request::default()) {
        Claim::Owner(owner) => owner,
        Claim::HandedOver => panic!("somebody else owns the channel"),
        Claim::Alone => panic!("the channel does not work"),
    }
}

/// Whether the owner has taken the file. A busy machine can miss the limit, so it gets more tries.
fn hands_over(channel: &Channel, request: &Request) -> bool {
    (0..20).any(|_| matches!(claim(channel, request), Claim::HandedOver))
}

fn files(owner: &Owner) -> Vec<PathBuf> {
    owner.arrivals.recv_timeout(LONG).unwrap().request.files
}

#[test]
fn a_second_claim_hands_over_its_files() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    let owner = owner(&channel);
    let sent = request("a.jpg");
    assert!(hands_over(&channel, &sent));
    assert_eq!(files(&owner), sent.files);
}

#[test]
fn other_data_folders_have_other_channels() {
    let folders = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let _first = owner(&channel_in(&folders[0]));
    let _second = owner(&channel_in(&folders[1]));
}

#[test]
fn the_channel_is_free_after_the_owner() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    for _ in 0..3 {
        let Owner { arrivals, server } = owner(&channel);
        drop(server);
        assert_eq!(
            arrivals.recv_timeout(LONG).unwrap_err(),
            RecvTimeoutError::Disconnected
        );
    }
}

#[test]
fn an_owner_that_does_not_answer_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    let _listener = Listener::claim(&channel.0).unwrap().unwrap();
    let begun = Instant::now();
    assert!(matches!(claim(&channel, &request("a.jpg")), Claim::Alone));
    // Timers of Windows can end up to one tick early.
    assert!(begun.elapsed() >= ANSWER / 2);
    assert!(begun.elapsed() < LONG);
}

#[test]
fn broken_callers_do_no_harm() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    let owner = owner(&channel);
    let deadline = Instant::now() + LONG;
    let connect = || Stream::connect(&channel.0, deadline).unwrap();

    let silent = connect();
    let mut sound = message::encode(&request("a.jpg")).unwrap();
    // Ends in the middle.
    let _ = write_all(&connect(), &sound[..sound.len() / 2], deadline);
    // Announces four gigabytes.
    let greedy = connect();
    write_all(&greedy, &[0xff; message::HEADER], deadline).unwrap();
    // Another version.
    sound[message::HEADER] += 1;
    let other = connect();
    write_all(&other, &sound, deadline).unwrap();
    let mut answer = [0];
    read_exact(&other, &mut answer, deadline).unwrap();
    assert_eq!(answer, [REFUSED]);

    let sent = request("b.jpg");
    assert!(hands_over(&channel, &sent));
    assert_eq!(files(&owner), sent.files);
    drop(silent);
}

#[test]
fn a_request_may_be_larger_than_the_buffers() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    let owner = owner(&channel);
    let names = (0..5000).map(|index| {
        let name = format!("a folder with a long name/picture {index}.jpg");
        std::path::absolute(name).unwrap()
    });
    let sent = Request::new(names.collect(), false);
    assert!(hands_over(&channel, &sent));
    assert_eq!(files(&owner), sent.files);
}

#[test]
fn a_wrong_path_is_refused_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let channel = channel_in(&folder);
    let owner = owner(&channel);
    let relative = Request::new(vec!["a.jpg".into()], false);
    assert!(matches!(claim(&channel, &relative), Claim::Alone));
    assert!(owner.arrivals.try_recv().is_err());
}
