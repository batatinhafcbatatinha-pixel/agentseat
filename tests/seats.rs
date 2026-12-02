use agentseat::seats::{Event, SeatState, Seats};

const H: isize = 0x1000;
const H2: isize = 0x2000;

fn alive(_: isize) -> bool {
    true
}

#[test]
fn take_same_window_twice_same_owner_same_id() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "Bloco de Notas".into()).unwrap();
    let b = s.take(1, H, "Bloco de Notas".into()).unwrap();
    assert_eq!(a, b);
    assert_eq!(s.list(1).len(), 1);
    assert_eq!(s.by_hwnd(H), Some(a));
}

#[test]
fn other_owner_rejected() {
    let mut s = Seats::new(3000);
    s.take(1, H, "x".into()).unwrap();
    assert_eq!(s.take(2, H, "x".into()), Err("janela já é assento de outra sessão".to_string()));
}

#[test]
fn user_input_pauses_then_resumes() {
    let mut s = Seats::new(3000);
    let id = s.take(1, H, "Bloco de Notas".into()).unwrap();
    assert!(s.can_act(id).is_ok());
    s.user_input(H, 1000);
    assert_eq!(s.can_act(id), Err("o usuário está usando esta janela; espere ele largar".to_string()));
    assert_eq!(s.drain_events(1), vec![Event::UserTookOver { seat: id }]);
    s.user_input(H, 2000);
    assert!(s.drain_events(1).is_empty());
    s.tick(4999, &alive);
    assert!(s.can_act(id).is_err());
    assert!(s.drain_events(1).is_empty());
    s.tick(5000, &alive);
    assert!(s.can_act(id).is_ok());
    assert_eq!(s.list(1)[0].state, SeatState::Active);
    assert_eq!(s.drain_events(1), vec![Event::UserLeft { seat: id }]);
}

#[test]
fn input_on_other_window_ignored() {
    let mut s = Seats::new(3000);
    let id = s.take(1, H, "x".into()).unwrap();
    s.user_input(H2, 1000);
    assert!(s.can_act(id).is_ok());
    assert!(s.drain_events(1).is_empty());
}

#[test]
fn closed_window_released() {
    let mut s = Seats::new(3000);
    let id = s.take(1, H, "x".into()).unwrap();
    s.tick(100, &|_| false);
    assert!(s.list(1).is_empty());
    assert_eq!(s.by_hwnd(H), None);
    assert_eq!(s.drain_events(1), vec![Event::WindowClosed { seat: id }]);
    assert!(s.can_act(id).is_err());
}

#[test]
fn global_stop_toggles() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "a".into()).unwrap();
    let b = s.take(2, H2, "b".into()).unwrap();
    s.toggle_stop();
    assert_eq!(s.can_act(a), Err("parada geral ativa".to_string()));
    assert_eq!(s.can_act(b), Err("parada geral ativa".to_string()));
    assert_eq!(s.drain_events(1), vec![Event::GlobalStop]);
    assert_eq!(s.drain_events(2), vec![Event::GlobalStop]);
    s.toggle_stop();
    assert!(s.can_act(a).is_ok());
    assert!(s.can_act(b).is_ok());
    assert_eq!(s.drain_events(1), vec![Event::GlobalResume]);
    assert_eq!(s.drain_events(2), vec![Event::GlobalResume]);
}

#[test]
fn release_owner_drops_all() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "a".into()).unwrap();
    s.take(1, H2, "b".into()).unwrap();
    assert!(s.release(2, a).is_err());
    s.release_owner(1);
    assert!(s.list(1).is_empty());
    assert_eq!(s.by_hwnd(H), None);
    // window is free again for another session
    assert!(s.take(2, H, "a".into()).is_ok());
}

#[test]
fn events_are_per_owner() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "a".into()).unwrap();
    s.take(2, H2, "b".into()).unwrap();
    s.user_input(H, 10);
    assert!(s.drain_events(2).is_empty());
    assert_eq!(s.drain_events(1), vec![Event::UserTookOver { seat: a }]);
    assert!(s.drain_events(1).is_empty());
}

#[test]
fn describe_texts() {
    assert_eq!(
        Event::UserTookOver { seat: 1 }.describe(),
        "o usuário assumiu o assento 1: suas ações nele estão pausadas"
    );
    assert_eq!(Event::UserLeft { seat: 1 }.describe(), "o usuário largou o assento 1: pode continuar");
    assert_eq!(Event::WindowClosed { seat: 1 }.describe(), "a janela do assento 1 fechou: assento liberado");
    assert_eq!(Event::GlobalStop.describe(), "parada geral (Ctrl+Alt+Pause): tudo pausado");
    assert_eq!(Event::GlobalResume.describe(), "parada geral desfeita");
}

#[test]
fn stop_and_resume_keep_user_control() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "a".into()).unwrap();
    s.user_input(H, 1000); // user holds the window until 4000
    s.drain_events(1);
    s.toggle_stop();
    s.toggle_stop(); // resume at once: the user is still on the window
    assert_eq!(s.can_act(a), Err("o usuário está usando esta janela; espere ele largar".to_string()));
    s.tick(2000, &|_| true);
    assert_eq!(s.drain_events(1), vec![Event::GlobalStop, Event::GlobalResume]);
    s.tick(4000, &|_| true);
    assert!(s.can_act(a).is_ok());
    assert_eq!(s.drain_events(1), vec![Event::UserLeft { seat: a }]);
}

#[test]
fn user_input_during_stop_still_counts() {
    let mut s = Seats::new(3000);
    let a = s.take(1, H, "a".into()).unwrap();
    s.toggle_stop();
    s.user_input(H, 1000);
    assert_eq!(s.can_act(a), Err("parada geral ativa".to_string()));
    s.toggle_stop();
    assert_eq!(s.can_act(a), Err("o usuário está usando esta janela; espere ele largar".to_string()));
    s.tick(4000, &|_| true);
    assert!(s.can_act(a).is_ok());
}
