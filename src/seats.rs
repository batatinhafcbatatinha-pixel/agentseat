//! Seat registry: which windows the AI holds, the user-takeover state machine and
//! the per-session event queue. Pure: the clock and window liveness are passed in.
use serde::Serialize;
use std::collections::HashMap;

pub type SeatId = u32;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SeatState {
    Active,
    UserControl { until_ms: u64 },
    Stopped,
}

#[derive(Clone, Debug, Serialize)]
pub struct Seat {
    pub id: SeatId,
    pub hwnd: isize,
    /// Session id of the MCP connection holding the seat.
    pub owner: u64,
    pub title: String,
    pub state: SeatState,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Event {
    UserTookOver { seat: SeatId },
    UserLeft { seat: SeatId },
    WindowClosed { seat: SeatId },
    GlobalStop,
    GlobalResume,
}

impl Event {
    /// The seat the event is about, if any.
    pub fn seat(&self) -> Option<SeatId> {
        match self {
            Event::UserTookOver { seat } | Event::UserLeft { seat } | Event::WindowClosed { seat } => Some(*seat),
            Event::GlobalStop | Event::GlobalResume => None,
        }
    }

    /// User-facing (pt-BR) description of the event.
    pub fn describe(&self) -> String {
        match self {
            Event::UserTookOver { seat } => {
                format!("o usuário assumiu o assento {seat}: suas ações nele estão pausadas")
            }
            Event::UserLeft { seat } => format!("o usuário largou o assento {seat}: pode continuar"),
            Event::WindowClosed { seat } => format!("a janela do assento {seat} fechou: assento liberado"),
            Event::GlobalStop => "parada geral (Ctrl+Alt+Pause): tudo pausado".to_string(),
            Event::GlobalResume => "parada geral desfeita".to_string(),
        }
    }
}

pub struct Seats {
    seats: Vec<Seat>,
    next_id: SeatId,
    grace_ms: u64,
    stopped: bool,
    events: HashMap<u64, Vec<Event>>,
}

impl Seats {
    pub fn new(grace_ms: u64) -> Seats {
        Seats { seats: Vec::new(), next_id: 1, grace_ms, stopped: false, events: HashMap::new() }
    }

    pub fn set_grace(&mut self, ms: u64) {
        self.grace_ms = ms;
    }

    fn push_event(&mut self, owner: u64, e: Event) {
        self.events.entry(owner).or_default().push(e);
    }

    /// Takes `hwnd` as a seat of `owner`. Taking the same window again returns the same id.
    pub fn take(&mut self, owner: u64, hwnd: isize, title: String) -> Result<SeatId, String> {
        if let Some(seat) = self.seats.iter_mut().find(|s| s.hwnd == hwnd) {
            if seat.owner != owner {
                return Err("janela já é assento de outra sessão".to_string());
            }
            seat.title = title;
            return Ok(seat.id);
        }
        let id = self.next_id;
        self.next_id += 1;
        let state = SeatState::Active; // the global stop is reported by `view`, not stored per seat
        self.seats.push(Seat { id, hwnd, owner, title, state });
        Ok(id)
    }

    pub fn release(&mut self, owner: u64, id: SeatId) -> Result<(), String> {
        match self.seats.iter().position(|s| s.id == id) {
            None => Err(format!("assento {id} não existe")),
            Some(i) if self.seats[i].owner != owner => Err(format!("assento {id} não é desta sessão")),
            Some(i) => {
                self.seats.remove(i);
                Ok(())
            }
        }
    }

    /// Drops every seat and pending event of a session (on disconnect).
    pub fn release_owner(&mut self, owner: u64) {
        self.seats.retain(|s| s.owner != owner);
        self.events.remove(&owner);
    }

    pub fn list(&self, owner: u64) -> Vec<Seat> {
        self.seats.iter().filter(|s| s.owner == owner).map(|s| self.view(s)).collect()
    }

    pub fn by_hwnd(&self, hwnd: isize) -> Option<SeatId> {
        self.seats.iter().find(|s| s.hwnd == hwnd).map(|s| s.id)
    }

    /// Real user input reached `hwnd`: its seat (if any) pauses until `now + grace`.
    pub fn user_input(&mut self, hwnd: isize, now_ms: u64) {
        let until_ms = now_ms + self.grace_ms;
        let Some(seat) = self.seats.iter_mut().find(|s| s.hwnd == hwnd) else { return };
        // also during a global stop: when it ends, a window the user is on must stay theirs
        match seat.state {
            SeatState::UserControl { .. } | SeatState::Stopped => seat.state = SeatState::UserControl { until_ms },
            SeatState::Active => {
                seat.state = SeatState::UserControl { until_ms };
                let (owner, id) = (seat.owner, seat.id);
                self.push_event(owner, Event::UserTookOver { seat: id });
            }
        }
    }

    /// Expires user control and drops seats whose window is gone.
    pub fn tick(&mut self, now_ms: u64, alive: &dyn Fn(isize) -> bool) {
        let mut events = Vec::new();
        self.seats.retain_mut(|seat| {
            if !alive(seat.hwnd) {
                events.push((seat.owner, Event::WindowClosed { seat: seat.id }));
                return false;
            }
            if let SeatState::UserControl { until_ms } = seat.state
                && now_ms >= until_ms
            {
                seat.state = SeatState::Active;
                events.push((seat.owner, Event::UserLeft { seat: seat.id }));
            }
            true
        });
        for (owner, e) in events {
            self.push_event(owner, e);
        }
    }

    /// Global stop hotkey: every seat reports `Stopped` and refuses actions, or back again.
    /// Per-seat user control keeps running underneath, so a resume never hands the AI a window
    /// the user is still on.
    pub fn toggle_stop(&mut self) {
        self.stopped = !self.stopped;
        let event = if self.stopped { Event::GlobalStop } else { Event::GlobalResume };
        let mut owners: Vec<u64> = Vec::new();
        for seat in &self.seats {
            if !owners.contains(&seat.owner) {
                owners.push(seat.owner);
            }
        }
        for owner in owners {
            self.push_event(owner, event.clone());
        }
    }

    /// A seat as the outside sees it: `Stopped` while the global stop is on.
    fn view(&self, seat: &Seat) -> Seat {
        let mut v = seat.clone();
        if self.stopped {
            v.state = SeatState::Stopped;
        }
        v
    }

    pub fn can_act(&self, id: SeatId) -> Result<(), String> {
        let seat = self.seats.iter().find(|s| s.id == id);
        if seat.is_some() && self.stopped {
            return Err("parada geral ativa".to_string());
        }
        match seat.map(|s| &s.state) {
            None => Err(format!("assento {id} não existe")),
            Some(SeatState::Active) => Ok(()),
            Some(SeatState::UserControl { .. }) => {
                Err("o usuário está usando esta janela; espere ele largar".to_string())
            }
            Some(SeatState::Stopped) => Err("parada geral ativa".to_string()),
        }
    }

    /// Every seat of every session.
    pub fn all(&self) -> Vec<Seat> {
        self.seats.iter().map(|s| self.view(s)).collect()
    }

    pub fn drain_events(&mut self, owner: u64) -> Vec<Event> {
        self.events.remove(&owner).unwrap_or_default()
    }
}
