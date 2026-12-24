//! Guards the promise never to call the site published without Arti's word.

use super::*;

#[test]
fn only_a_confirmed_publication_without_obstacles_is_ready() {
    let offline = Some("this computer seems to be offline");
    let ready = |state, before, obstacle| {
        let report = Report::launched(state, before, obstacle);
        let published = report.phase == Phase::Published;
        assert_eq!(report.state == ServiceState::Ready, published, "{report:?}");
        published
    };
    for before in [false, true] {
        assert!(ready(State::Running, before, None));
        assert!(ready(State::DegradedReachable, before, None));
        assert!(!ready(State::Running, before, offline));
        for state in [
            State::Shutdown,
            State::Bootstrapping,
            State::DegradedUnreachable,
            State::Recovering,
            State::Broken,
        ] {
            assert!(!ready(state, before, None), "{state:?}");
        }
    }
}

#[test]
fn an_interruption_differs_from_the_first_publication() {
    let phase = |before| Report::launched(State::Recovering, before, None).phase;
    assert_eq!(phase(false), Phase::Publishing);
    assert_eq!(phase(true), Phase::Reconnecting);
}
