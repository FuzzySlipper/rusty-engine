use std::sync::mpsc::channel;

use super::*;

const LONG: Duration = Duration::from_secs(1000);

/// One call that takes arrivals and a value, and publishes what it made.
fn call(step: u64, arrived: &Receiver<u64>, early: &mut Vec<u64>, clock: u32) -> (Vec<u64>, u32) {
    begin_call("update", step);
    let got = arrivals("tiles", arrived, early, |tile| *tile);
    let clock = value("clock", clock);
    publish("sum", &(got.iter().sum::<u64>() + u64::from(clock)));
    end_call();
    (got, clock)
}

fn recorded(directory: &Path) -> std::path::PathBuf {
    let path = directory.join("session.jsonl.zst");
    let mut tape = Some(Tape::record(&path).unwrap());
    let (send, arrived) = channel();
    let sent: [&[u64]; 4] = [&[], &[3, 1], &[], &[2]];
    for (step, tiles) in sent.into_iter().enumerate() {
        tiles.iter().for_each(|tile| send.send(*tile).unwrap());
        let at = Duration::from_millis(16 * step as u64);
        tape.as_mut().unwrap().asked(at, &step, false);
        let held = hold(&mut tape);
        call(step as u64, &arrived, &mut Vec::new(), 7 + step as u32 / 2);
        drop(held);
        tape.as_mut().unwrap().done();
    }
    path
}

#[test]
fn a_replay_takes_in_what_the_recorded_run_did_when_it_did() {
    let directory = tempfile::tempdir().unwrap();
    let path = recorded(directory.path());
    let mut tape = Some(Tape::replay(&path).unwrap());
    let (send, arrived) = channel();
    // Here every tile but the last is there from the start, in another order.
    [1, 2, 3]
        .into_iter()
        .for_each(|tile| send.send(tile).unwrap());
    let (mut early, mut took) = (Vec::new(), Vec::new());
    while let Some((_, step)) = tape.as_mut().unwrap().next::<u64>(LONG) {
        let held = hold(&mut tape);
        took.push(call(step, &arrived, &mut early, 99));
        drop(held);
        tape.as_mut().unwrap().done();
    }
    let recorded = vec![(vec![], 7), (vec![3, 1], 7), (vec![], 8), (vec![2], 8)];
    assert_eq!(took, recorded);
    let progress = tape.unwrap().progress().unwrap();
    assert!(
        progress.finished && progress.differences.is_empty(),
        "{progress:?}"
    );
    assert_eq!(progress.calls, 4);
}

#[test]
fn a_replay_names_the_first_call_and_the_part_that_differ() {
    let directory = tempfile::tempdir().unwrap();
    let path = recorded(directory.path());
    let mut tape = Some(Tape::replay(&path).unwrap());
    let (send, arrived) = channel();
    [3, 1, 2]
        .into_iter()
        .for_each(|tile| send.send(tile).unwrap());
    let mut early = Vec::new();
    while let Some((_, step)) = tape.as_mut().unwrap().next::<u64>(LONG) {
        let held = hold(&mut tape);
        begin_call("update", step);
        arrivals("tiles", &arrived, &mut early, |tile| *tile);
        value("clock", 0_u32);
        // Right in the first two calls only.
        let sums = [7_u64, 11, 0, 0];
        publish("sum", &sums[step as usize]);
        end_call();
        drop(held);
        tape.as_mut().unwrap().done();
    }
    let progress = tape.unwrap().progress().unwrap();
    assert_eq!(progress.differing_calls, 2);
    let [difference] = &progress.differences[..] else {
        panic!("{progress:?}");
    };
    assert_eq!((difference.part.as_str(), difference.call), ("sum", 2));
    assert_eq!((difference.step, difference.calls), (2, 2));
}

#[test]
fn a_recording_that_takes_some_digests_compares_only_those() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.jsonl.zst");
    let run = |mut tape: Option<Tape>, sums: [u64; 4]| {
        for (step, sum) in sums.iter().enumerate() {
            let step = step as u64;
            let tape = &mut tape;
            tape.as_mut().unwrap().next::<u64>(LONG);
            tape.as_mut().unwrap().asked(Duration::ZERO, &step, false);
            let held = hold(tape);
            begin_call("update", step);
            publish("sum", sum);
            end_call();
            drop(held);
        }
        tape.unwrap().progress()
    };
    let mut tape = Tape::record(&path).unwrap();
    tape.compare_one_in(2);
    run(Some(tape), [1, 2, 3, 4]);
    let progress = run(Some(Tape::replay(&path).unwrap()), [1, 0, 0, 4]).unwrap();
    assert_eq!((progress.calls, progress.compared_calls), (4, 2));
    assert_eq!(
        (progress.differing_calls, progress.differences[0].call),
        (1, 2)
    );
}

#[test]
fn what_is_asked_beside_the_tape_takes_nothing_in() {
    let directory = tempfile::tempdir().unwrap();
    let path = recorded(directory.path());
    let mut tape = Some(Tape::replay(&path).unwrap());
    let (send, arrived) = channel();
    send.send(3).unwrap();
    let held = hold_aside(&mut tape);
    assert_eq!(call(0, &arrived, &mut Vec::new(), 1), (vec![], 1));
    assert!(!ready("done", || true));
    drop(held);
    assert_eq!(tape.unwrap().progress().unwrap().calls, 0);
}

/// The recorded run dies in its second call: what it was asked and what it had
/// taken in are on the tape, and a replay has them again.
#[test]
fn a_replay_runs_into_the_call_that_crashed_with_what_it_had() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("session.jsonl.zst");
    let mut tape = Some(Tape::record(&path).unwrap());
    let (send, arrived) = channel();
    let ask = |tape: &mut Option<Tape>, step: u64| {
        let at = Duration::from_millis(16 * step);
        tape.as_mut().unwrap().asked(at, &step, false);
    };
    ask(&mut tape, 0);
    let held = hold(&mut tape);
    call(0, &arrived, &mut Vec::new(), 7);
    drop(held);
    ask(&mut tape, 1);
    let held = hold(&mut tape);
    begin_call("update", 1);
    send.send(5).unwrap();
    arrivals("tiles", &arrived, &mut Vec::new(), |tile| *tile);
    // The file as it is while the call runs.
    let crashed = directory.path().join("crashed.jsonl.zst");
    let until = Instant::now() + PATIENCE;
    loop {
        std::fs::copy(&path, &crashed).unwrap();
        if file::read(&crashed).unwrap().len() == 5 || Instant::now() > until {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(held);

    let mut tape = Some(Tape::replay(&crashed).unwrap());
    let (send, arrived) = channel();
    send.send(5).unwrap();
    let (mut early, mut took) = (Vec::new(), Vec::new());
    while let Some((_, step)) = tape.as_mut().unwrap().next::<u64>(LONG) {
        let held = hold(&mut tape);
        took.push(call(step, &arrived, &mut early, 7));
        drop(held);
        tape.as_mut().unwrap().done();
    }
    assert_eq!(took, [(vec![], 7), (vec![5], 7)]);
    let progress = tape.unwrap().progress().unwrap();
    assert!(progress.finished && progress.differences.is_empty());
}

#[test]
fn a_digest_tells_apart_what_differs() {
    #[derive(Serialize)]
    enum Op {
        Move { to: [f32; 3] },
        Hide { visible: Option<bool> },
    }
    let digest = |op: Op| digest::digest(&op);
    let (name, moved) = digest(Op::Move {
        to: [1.0, 2.0, 3.0],
    });
    assert_eq!(name, Some("Move"));
    assert_ne!(
        moved,
        digest(Op::Move {
            to: [1.0, 3.0, 2.0]
        })
        .1
    );
    assert_eq!(
        moved,
        digest(Op::Move {
            to: [1.0, 2.0, 3.0]
        })
        .1
    );
    let hidden = [None, Some(true), Some(false)].map(|visible| digest(Op::Hide { visible }).1);
    assert!(hidden[0] != hidden[1] && hidden[1] != hidden[2] && hidden[0] != hidden[2]);
}
