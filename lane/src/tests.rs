use super::*;
use std::io::{BufRead, BufReader};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

#[test]
fn a_datagram_carries_what_may_have_been_lost() {
    let mut s = Said::default();
    assert!(s.datagrams("a.1", 0).is_empty());
    for l in ["next", "prev"] { s.add(l); }
    let d = s.datagrams("a.1", 7).concat();
    assert_eq!(d, "a.1 7\n#1 next\n#2 prev\n");
    let (head, heard, asks, lines) = opened(d.as_bytes()).unwrap();
    assert_eq!((head, heard, asks, lines.collect::<Vec<_>>()), ("a.1", 7, false, vec![(1, "next"), (2, "prev")]));
    s.heard(1);
    assert_eq!(s.datagrams("a.1", 7), ["a.1 7\n#2 prev\n"]);
    s.add(&"x".repeat(5000));
    s.add("ok");
    assert_eq!(s.datagrams("a.1", 7), ["a.1 7\n#2 prev\n"], "only TCP carries what doesn't fit, and what follows waits for it");
    s.heard(3);
    assert_eq!(s.datagrams("a.1", 7), ["a.1 7\n#4 ok\n"]);
    for _ in 0..200 { s.add(&"y".repeat(40)); }
    let many = s.datagrams("a.1", 7);
    assert!(many.len() == MOST && many.iter().all(|d| d.len() <= ROOM) && many[1].starts_with("a.1 7\n#"));
    assert!(opened(b"a.1 3 ?\n").unwrap().2);
}

type Words = Arc<Mutex<Vec<String>>>;

/// A computer that writes down what happens and answers it, and the connections it has.
fn computer() -> (u16, Arc<Hub>, Words, Arc<Mutex<Vec<TcpStream>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hub = Arc::new(Hub::default());
    hub.bind(("127.0.0.1", port)).unwrap();
    let (did, live) = (Words::default(), Arc::new(Mutex::new(Vec::<TcpStream>::new())));
    let (hub2, did2, live2) = (hub.clone(), did.clone(), live.clone());
    std::thread::spawn(move || for stream in listener.incoming().flatten() {
        let (hub, did, live) = (hub2.clone(), did2.clone(), live2.clone());
        std::thread::spawn(move || {
            live.lock().unwrap().push(stream.try_clone().unwrap());
            let echo: Arc<Mutex<Option<Arc<Conn>>>> = Arc::default();
            let e = echo.clone();
            let conn = Conn::new(stream.try_clone().unwrap(), move |line| {
                if line == "p" { return; }
                did.lock().unwrap().push(line.to_owned());
                if let Some(c) = &*e.lock().unwrap() { c.say(format!("did {line}")); }
            }).unwrap();
            *echo.lock().unwrap() = Some(conn.clone());
            for line in BufReader::new(stream).lines() { let Ok(line) = line else { break }; conn.take(&hub, &line, || "yes".into()); }
            *echo.lock().unwrap() = None;
            conn.end();
        });
    });
    (port, hub, did, live)
}

fn cut(live: &Mutex<Vec<TcpStream>>) { for s in live.lock().unwrap().drain(..) { let _ = s.shutdown(Shutdown::Both); } }

fn restart(hub: &Hub, live: &Mutex<Vec<TcpStream>>) { hub.forget(); cut(live); }

fn phone(port: u16) -> (Sender<String>, Arc<Mutex<usize>>) {
    let (out, commands) = channel();
    let ups = Arc::new(Mutex::new(0));
    let (u, plan) = (ups.clone(), Plan {
        address: format!("127.0.0.1:{port}"), port, hello: String::new(), agreed: |l| l == "yes", blob: |_| None, keep: |_, _| true, merge: |l| l,
    });
    std::thread::spawn(move || run(plan, commands, move |e| { if matches!(e, Event::Up) { *u.lock().unwrap() += 1; } true }));
    std::thread::sleep(Duration::from_millis(200));
    (out, ups)
}

/// Every connection dies again and again, and still each message happens once, in order, both ways.
#[test]
fn everything_happens_once_and_in_order_over_dying_connections() {
    let (port, _hub, did, live) = computer();
    let (out, ups) = phone(port);
    for i in 0..300 {
        out.send(i.to_string()).unwrap();
        std::thread::sleep(Duration::from_millis(3));
        if i % 50 == 25 { cut(&live); }
    }
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(*did.lock().unwrap(), (0..300).map(|i| i.to_string()).collect::<Vec<_>>());
    assert!(*ups.lock().unwrap() >= 6);
}

/// The computer's program is started anew under an open app, with nothing on its way.
#[test]
fn taps_go_on_happening_after_the_computer_was_started_anew() {
    let (port, hub, did, live) = computer();
    let (out, _) = phone(port);
    for round in 0..3 {
        for l in ["a", "b"] { out.send(format!("{l}{round}")).unwrap(); }
        std::thread::sleep(Duration::from_millis(400));
        restart(&hub, &live);
        std::thread::sleep(Duration::from_millis(300 * round));
    }
    out.send("last".into()).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(did.lock().unwrap().join(" "), "a0 b0 a1 b1 a2 b2 last");
}

/// The same in the middle of everything: nothing is lost or out of order. What the computer did right
/// before it stopped, without having said so, may happen again: it no longer knows.
#[test]
fn nothing_is_lost_when_the_computer_is_started_anew_under_way() {
    let (port, hub, did, live) = computer();
    let (out, _) = phone(port);
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64;
    let mut dice = |n: u64| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) % n };
    let (mut anew, count) = (0, 1200);
    for i in 0..count {
        out.send(i.to_string()).unwrap();
        std::thread::sleep(Duration::from_micros(500 + dice(4000)));
        match dice(60) { 0 => { restart(&hub, &live); anew += 1; } 1 => cut(&live), _ => {} }
    }
    std::thread::sleep(Duration::from_millis(1500));
    let (mut next, mut twice) = (0, 0);
    for n in did.lock().unwrap().iter().map(|n| n.parse::<i32>().unwrap()) {
        assert!(n <= next, "{next} to {} were lost", n - 1);
        if n == next { next += 1; } else { twice += 1; }
    }
    assert_eq!(next, count);
    assert!(twice <= anew * 12, "{twice} twice in {anew} starts");
}

/// Lines the phone had to let go of don't block the ones after them.
#[test]
fn a_gap_in_the_numbers_is_passed() {
    let (port, _hub, did, _live) = computer();
    let say = |words: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        std::io::Write::write_all(&mut s, words.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        s
    };
    let _a = say("lane x.1\n#1 a\n#2 b\n");
    let _b = say("lane x.2\n#2 b\n#3 c\n");
    let _c = say("lane x.3\n#300 d\n#301 e\n#301 e\n");
    assert_eq!(did.lock().unwrap().join(" "), "a b c d e");
}
