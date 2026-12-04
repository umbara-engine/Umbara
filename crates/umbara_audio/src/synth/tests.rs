use super::*;

const RATE: u32 = 48_000;
const DT: f32 = 1.0 / RATE as f32;

fn program(text: &str) -> Arc<Program> {
    match Program::parse(text, &mut |_| None) {
        Ok(p) => Arc::new(p),
        Err(e) => unreachable!("{e}"),
    }
}

fn error(text: &str) -> String {
    match Program::parse(text, &mut |_| None) {
        Ok(_) => unreachable!("refused: {text}"),
        Err(e) => e,
    }
}

/// What an expression comes to, with parameter `a` at 2 and the time at 0.
fn value(expr: &str) -> f32 {
    let p = program(&format!(
        r#"Synth(params: [(name: "a", value: 2, min: -10, max: 10)], nodes: [("x", Math("{expr}"))], output: "x")"#
    ));
    let mut v = Voice::new(p);
    v.next(DT);
    v.outs[0]
}

fn rms(s: &[f32]) -> f32 {
    (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

fn peak(s: &[f32]) -> f32 {
    s.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

/// How many times it goes from below 0 to 0 or above.
fn rises(s: &[f32]) -> usize {
    s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
}

/// The presets, and the template new synths start from.
const ALL: [(&str, &str); 6] = [
    PRESETS[0],
    PRESETS[1],
    PRESETS[2],
    PRESETS[3],
    PRESETS[4],
    ("New", TEMPLATE),
];

#[test]
fn synth_files_are_told_from_recordings() {
    assert!(is_synth(b"Synth(nodes: [], output: 0)"));
    assert!(is_synth(b"\xEF\xBB\xBF// a comment\n/* another */ Synth ("));
    assert!(!is_synth(b"RIFF....WAVEfmt "));
    assert!(!is_synth(b"OggS\0\x02"));
    assert!(!is_synth(b"Synthesis"));
    assert!(!is_synth(&[0xff, 0xfe, 0x00]));
    for (name, text) in ALL {
        assert!(is_synth(text.as_bytes()), "{name}");
    }
}

#[test]
fn expressions_are_worked_out() {
    assert_eq!(value("a * 3 + 1"), 7.0);
    assert_eq!(value("(a + 1) * 2"), 6.0);
    assert_eq!(value("2 ^ 3 ^ 2"), 512.0);
    assert_eq!(value("-a ^ 2"), -4.0);
    assert_eq!(value("7 % 4"), 3.0);
    assert_eq!(value("1 / 0"), 0.0, "no infinities");
    assert_eq!(value("a < 3"), 1.0);
    assert_eq!(value("a >= 3"), 0.0);
    assert_eq!(value("clamp(a, 0, 1)"), 1.0);
    assert_eq!(value("lerp(10, 20, 0.25)"), 12.5);
    assert_eq!(value("map(5, 0, 10)"), 0.5);
    assert_eq!(value("map(50, 0, 10)"), 1.0);
    assert_eq!(value("min(a, 1) + max(a, 5)"), 6.0);
    assert_eq!(value("step(1, a)"), 1.0);
    assert_eq!(value("time"), 0.0);
    assert!((value("db(-6)") - 0.501).abs() < 0.001);
    assert!((value("sin(pi / 2)") - 1.0).abs() < 1e-6);
    assert_eq!(value("1e3"), 1000.0);
    // What comes out is kept within ±4 (a mistake can't deafen anyone).
    let p = program(r#"Synth(nodes: [("x", Math("100"))], output: "x")"#);
    assert_eq!(Voice::new(p).next(DT), 4.0);
}

#[test]
fn mistakes_are_told_plainly() {
    let e = error(r#"Synth(nodes: [("x", Math("y + 1"))], output: "x")"#);
    assert!(e.contains("\"y\" is neither a parameter nor a unit"), "{e}");
    // A unit reads only those above it.
    let e = error(r#"Synth(nodes: [("x", Math("z")), ("z", Math("1"))], output: "x")"#);
    assert!(e.contains("x: \"z\""), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("x"))], output: "x")"#);
    assert!(e.contains("\"x\" is neither"), "itself: {e}");
    let e = error(r#"Synth(nodes: [("x", Math("1")), ("x", Math("2"))], output: "x")"#);
    assert!(e.contains("names two things"), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("clamp(1, 2)"))], output: "x")"#);
    assert!(e.contains("clamp takes 3 values"), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("wobble(1)"))], output: "x")"#);
    assert!(e.contains("no function \"wobble\""), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("1 +"))], output: "x")"#);
    assert!(e.contains("missing"), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("(1"))], output: "x")"#);
    assert!(e.contains("\")\" is missing"), "{e}");
    let e = error(r#"Synth(nodes: [("e", Envelope(attack: 0.1))], output: "e")"#);
    assert!(e.contains("a gate, a trigger or both"), "{e}");
    let e = error(
        r#"Synth(nodes: [("f", Firing(rpm: 900, cylinders: 4, gains: [1, 1]))], output: "f")"#,
    );
    assert!(e.contains("one for each cylinder (4)"), "{e}");
    let e = error(r#"Synth(nodes: [("s", Sample(clip: "nope"))], output: "s")"#);
    assert!(e.contains("no audio clip nope"), "{e}");
    let e = error(r#"Synth(nodes: [], output: 0)"#);
    assert!(e.contains("at least one node"), "{e}");
    let e = error(r#"Synth(params: [(name: "sin")], nodes: [("x", Math("1"))], output: "x")"#);
    assert!(e.contains("can't name a parameter"), "{e}");
    let e = error(r#"Synth(nodes: [("x", Math("1"))], output: "x", colour: 3)"#);
    assert!(e.contains("colour"), "an unknown field: {e}");
    let e = error(r#"Synth(nodes: [("x", Math("1"))], output: "x", length: 0)"#);
    assert!(e.contains("length"), "{e}");
}

#[test]
fn every_preset_reads_and_sounds() {
    for (name, text) in ALL {
        let p = program(text);
        let s = Voice::new(p.clone()).render(RATE, 1.0);
        assert!(s.iter().all(|v| v.is_finite()), "{name}");
        assert!(rms(&s) > 0.01, "{name} is heard: {}", rms(&s));
        assert!(peak(&s) <= 1.0, "{name} doesn't clip: {}", peak(&s));
    }
}

#[test]
fn oscillators_play_their_frequency() {
    for wave in ["Sine", "Saw", "Square", "Triangle"] {
        let p = program(&format!(
            r#"Synth(nodes: [("o", Osc(wave: {wave}, freq: 440))], output: "o")"#
        ));
        let s = Voice::new(p).render(RATE, 1.0);
        let n = rises(&s);
        assert!((438..=442).contains(&n), "{wave}: {n} cycles in a second");
        assert!(peak(&s) <= 1.1 && peak(&s) > 0.9, "{wave}: {}", peak(&s));
    }
}

#[test]
fn an_engine_fires_at_its_revs() {
    // 3000 rpm, 8 cylinders, four strokes: 3000 / 60 × 8 / 2 = 200 firings a second.
    let p = program(
        r#"Synth(
            params: [(name: "rpm", value: 3000, min: 0, max: 10000)],
            nodes: [("f", Firing(rpm: "rpm", cylinders: 8, pulse: 0.0005))],
            output: "f",
        )"#,
    );
    let mut v = Voice::new(p.clone());
    let s = v.render(RATE, 1.0);
    let fired = s.windows(2).filter(|w| w[1] > w[0] + 0.5).count();
    assert!((199..=201).contains(&fired), "{fired} firings");
    // Twice the revs, twice the firings.
    v.jump(0, 6000.0);
    let s = v.render(RATE, 1.0);
    let fired = s.windows(2).filter(|w| w[1] > w[0] + 0.5).count();
    assert!((399..=401).contains(&fired), "{fired} firings");
    // Uneven gaps (degrees of the crank) keep the count, not the spacing.
    let p = program(
        r#"Synth(nodes: [("f", Firing(rpm: 1200, cylinders: 2, intervals: [270, 450], pulse: 0.0005))], output: "f")"#,
    );
    let s = Voice::new(p).render(RATE, 1.0);
    let at: Vec<usize> = s
        .windows(2)
        .enumerate()
        .filter(|(_, w)| w[1] > w[0] + 0.5)
        .map(|(i, _)| i)
        .collect();
    assert!((19..=21).contains(&at.len()), "{} firings", at.len());
    let gaps: Vec<usize> = at.windows(2).map(|w| w[1] - w[0]).collect();
    // A cycle (two turns) at 1200 rpm is 0.1 s: 270° of it 1800 samples, 450° 3000.
    assert!(gaps.iter().any(|g| g.abs_diff(1800) < 10), "{gaps:?}");
    assert!(gaps.iter().any(|g| g.abs_diff(3000) < 10), "{gaps:?}");
}

#[test]
fn filters_let_through_what_they_should() {
    let level = |mode: &str, freq: f32| {
        let p = program(&format!(
            r#"Synth(nodes: [
                ("o", Osc(wave: Sine, freq: {freq})),
                ("f", Filter(input: "o", mode: {mode}, cutoff: 1000)),
            ], output: "f")"#
        ));
        let s = Voice::new(p).render(RATE, 0.5);
        rms(&s[RATE as usize / 10..]) / std::f32::consts::FRAC_1_SQRT_2
    };
    assert!(level("LowPass", 100.0) > 0.95);
    assert!(level("LowPass", 10_000.0) < 0.02);
    assert!(level("HighPass", 100.0) < 0.02);
    assert!(level("HighPass", 10_000.0) > 0.95);
    assert!(level("BandPass", 1000.0) > 0.6);
    assert!(level("BandPass", 50.0) < 0.1);
    assert!(level("Notch", 1000.0) < 0.05);
    assert!(level("Notch", 10_000.0) > 0.95);
}

#[test]
fn parameters_glide_without_clicks() {
    let text = |smooth: f32| {
        format!(
            r#"Synth(
                params: [(name: "level", value: 0, min: 0, max: 1, smooth: {smooth})],
                nodes: [("o", Osc(wave: Sine, freq: 100))],
                output: "o * level",
            )"#
        )
    };
    let jump = |smooth: f32| {
        let mut v = Voice::new(program(&text(smooth)));
        // A quarter of the way into its cycle (its peak), then turned up all at once.
        let before = v.render(RATE, 0.0025);
        v.set(0, 1.0);
        let s: Vec<f32> = before.into_iter().chain(v.render(RATE, 0.2)).collect();
        let biggest = s.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        (biggest, v.value(0).unwrap_or(0.0))
    };
    let (step, at) = jump(0.0);
    assert!(step > 0.9 && at == 1.0, "unsmoothed it jumps: {step}");
    let (step, at) = jump(0.02);
    assert!(step < 0.02, "smoothed it glides: {step}");
    assert!(at > 0.99, "and gets there: {at}");
    // Out of range: kept in it.
    let mut v = Voice::new(program(&text(0.0)));
    v.set(0, 5.0);
    v.next(DT);
    assert_eq!(v.value(0), Some(1.0));
    v.set(0, f32::NAN);
    v.next(DT);
    assert_eq!(v.value(0), Some(1.0), "nonsense ignored");
}

#[test]
fn envelopes_follow_gates_and_triggers() {
    let p = program(
        r#"Synth(
            params: [(name: "held", value: 0)],
            nodes: [
                ("g", Envelope(attack: 0.01, decay: 0.01, sustain: 0.5, release: 0.02, gate: "held")),
                ("t", Envelope(attack: 0.01, decay: 0.02, sustain: 0, release: 0.01, trigger: "hit")),
                ("s", Envelope(attack: 0, decay: 0.05, sustain: 0, trigger: "start")),
            ],
            output: "0",
        )"#,
    );
    assert_eq!(p.events(), ["start", "hit"]);
    let mut v = Voice::new(p);
    let outs = |v: &Voice| (v.outs[0], v.outs[1], v.outs[2]);
    v.next(DT);
    assert_eq!(outs(&v).2, 1.0, "start fires as it begins");
    v.render(RATE, 0.1);
    assert_eq!(outs(&v), (0.0, 0.0, 0.0), "nothing held");
    // A gate: attack, decay to its sustain, held, then released.
    v.jump(0, 1.0);
    v.render(RATE, 0.005);
    assert!(
        (outs(&v).0 - 0.5).abs() < 0.02,
        "halfway up: {}",
        outs(&v).0
    );
    v.render(RATE, 0.1);
    assert!((outs(&v).0 - 0.5).abs() < 1e-4, "sustained");
    v.jump(0, 0.0);
    v.render(RATE, 0.01);
    assert!(
        (outs(&v).0 - 0.25).abs() < 0.02,
        "releasing: {}",
        outs(&v).0
    );
    v.render(RATE, 0.02);
    assert_eq!(outs(&v).0, 0.0, "released");
    // A trigger: up and down by itself.
    v.trigger(1);
    v.render(RATE, 0.01);
    assert!(outs(&v).1 > 0.95, "up: {}", outs(&v).1);
    v.render(RATE, 0.05);
    assert_eq!(outs(&v).1, 0.0, "and down");
}

#[test]
fn envelope_times_and_sustain_follow_parameters() {
    // A synth's knobs: its envelope's attack, sustain and release set by scripts.
    let p = program(
        r#"Synth(
            params: [
                (name: "held", value: 0),
                (name: "attack", value: 0.1, smooth: 0),
                (name: "sustain", value: 0.5, smooth: 0),
                (name: "release", value: 0.02, smooth: 0),
            ],
            nodes: [("e", Envelope(attack: "attack", decay: 0.01, sustain: "sustain", release: "release * 2", gate: "held"))],
            output: "e",
        )"#,
    );
    let mut v = Voice::new(p);
    v.jump(0, 1.0);
    v.render(RATE, 0.01);
    assert!(
        (v.outs[0] - 0.1).abs() < 0.01,
        "a slow attack: {}",
        v.outs[0]
    );
    // Quicker now: the rest of the way in a hundredth of a second.
    v.jump(1, 0.01);
    v.render(RATE, 0.1);
    assert!((v.outs[0] - 0.5).abs() < 1e-4, "sustained: {}", v.outs[0]);
    v.jump(2, 0.8);
    v.render(RATE, 0.001);
    assert!(
        (v.outs[0] - 0.8).abs() < 1e-4,
        "a new sustain: {}",
        v.outs[0]
    );
    // Released over twice the parameter's 0.02 s.
    v.jump(0, 0.0);
    v.render(RATE, 0.02);
    assert!(
        (v.outs[0] - 0.4).abs() < 0.02,
        "half released: {}",
        v.outs[0]
    );
    v.render(RATE, 0.03);
    assert_eq!(v.outs[0], 0.0, "released");
}

#[test]
fn a_synth_with_a_length_ends_or_starts_over() {
    let p = program(text_with_length());
    let mut v = Voice::new(p);
    v.render(RATE, 1.0);
    assert!(v.ended());
    assert!((v.time() - 0.25).abs() < 0.001, "{}", v.time());
    v.restart();
    assert!(!v.ended() && v.time() == 0.0);
    v.next(DT);
    assert_eq!(v.outs[0], 1.0, "start fires again");
}

fn text_with_length() -> &'static str {
    r#"Synth(nodes: [("e", Envelope(decay: 0.1, sustain: 0, trigger: "start"))], output: "e", length: 0.25)"#
}

#[test]
fn the_same_seed_makes_the_same_sound() {
    let noise = |seed: u32| {
        let p = program(&format!(
            r#"Synth(nodes: [("n", Noise(color: Pink))], output: "n", seed: {seed})"#
        ));
        Voice::new(p).render(RATE, 0.1)
    };
    assert_eq!(noise(7), noise(7));
    assert_ne!(noise(7), noise(8));
    for color in ["White", "Pink", "Brown"] {
        let p = program(&format!(
            r#"Synth(nodes: [("n", Noise(color: {color}))], output: "n")"#
        ));
        let s = Voice::new(p).render(RATE, 1.0);
        assert!(rms(&s) > 0.05 && peak(&s) <= 1.0, "{color}: {}", rms(&s));
    }
}

#[test]
fn delays_echo_and_crushers_quantize() {
    let p = program(
        r#"Synth(nodes: [
            ("click", Envelope(attack: 0, decay: 0, sustain: 0, trigger: "start")),
            ("echo", Delay(input: "click", time: 0.01, feedback: 0.5)),
        ], output: "echo")"#,
    );
    let s = Voice::new(p).render(RATE, 0.05);
    let at = |i: usize| s.get(i).copied().unwrap_or(0.0);
    assert!(at(0) > 0.9, "the click: {}", at(0));
    assert!(
        (at(480) - 0.5).abs() < 0.05,
        "its echo 10 ms on: {}",
        at(480)
    );
    assert!((at(960) - 0.25).abs() < 0.05, "and the next: {}", at(960));
    let p = program(
        r#"Synth(nodes: [
            ("o", Osc(wave: Sine, freq: 50)),
            ("c", Crush(input: "o", bits: 2, rate: 8000)),
        ], output: "c")"#,
    );
    let s = Voice::new(p).render(RATE, 0.1);
    let mut levels: Vec<i32> = s.iter().map(|v| (v * 100.0).round() as i32).collect();
    levels.sort_unstable();
    levels.dedup();
    assert!(levels.len() <= 5, "{levels:?}");
    // Held for 6 samples at a time (48000 / 8000).
    let changes = s.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(changes <= 800, "{changes}");
}

#[test]
fn recorded_clips_play_at_their_pitch() {
    // A ramp, 0 to 1 over 100 samples, recorded at 24 kHz.
    let ramp: Arc<[f32]> = (0..100).map(|i| i as f32 / 100.0).collect();
    let mut asked = Vec::new();
    let mut samples = |g: &str| {
        asked.push(g.to_owned());
        Some((ramp.clone(), 24_000))
    };
    let p = match Program::parse(
        r#"Synth(nodes: [("s", Sample(clip: "ramp", pitch: 2, looping: false))], output: "s")"#,
        &mut samples,
    ) {
        Ok(p) => Arc::new(p),
        Err(e) => unreachable!("{e}"),
    };
    assert_eq!(asked, ["ramp"]);
    let s = Voice::new(p).render(RATE, 0.01);
    // At 48 kHz, twice as fast as recorded at 24: a sample of the clip a sample.
    assert!((s[10] - 0.1).abs() < 1e-4, "{}", s[10]);
    assert_eq!(s[150], 0.0, "over, not looping");
}

/// A synth as kira plays it: parameters and events from the game, volume, pause and stop.
#[test]
fn a_synth_plays_as_a_sound() {
    let p = program(
        r#"Synth(
            params: [(name: "level", value: 1, smooth: 0)],
            nodes: [
                ("o", Osc(wave: Square, freq: 100)),
                ("hit", Envelope(attack: 0, decay: 0.01, sustain: 0, trigger: "hit")),
            ],
            output: "o * level * 0.5 + hit",
        )"#,
    );
    let info = kira::info::MockInfoBuilder::new().build();
    let Ok((mut sound, handle)) = SynthData::new(p).with("level", 0.5).into_sound() else {
        unreachable!("it starts");
    };
    let mut block = vec![Frame::ZERO; 480];
    let mut play = |sound: &mut Box<dyn Sound>| {
        sound.on_start_processing();
        sound.process(&mut block, f64::from(DT), &info);
        block.iter().map(|f| f.left).collect::<Vec<f32>>()
    };
    let s = play(&mut sound);
    assert!(
        (peak(&s) - 0.25).abs() < 0.01,
        "its level, set before: {}",
        peak(&s)
    );
    assert!(handle.time() > 0.0099);
    assert!(handle.set("level", 0.2));
    assert!(!handle.set("nothing", 1.0));
    let s = play(&mut sound);
    assert!((peak(&s[100..]) - 0.1).abs() < 0.01, "set: {}", peak(&s));
    assert!(handle.trigger("hit"));
    assert!(!handle.trigger("nothing"));
    let s = play(&mut sound);
    assert!(peak(&s) > 0.9, "the hit: {}", peak(&s));
    handle.set_volume(0.0, 0.0);
    play(&mut sound);
    let s = play(&mut sound);
    assert_eq!(peak(&s), 0.0, "silenced");
    handle.set_volume(1.0, 0.0);
    handle.pause(true);
    play(&mut sound);
    let t = handle.time();
    let s = play(&mut sound);
    assert_eq!(peak(&s), 0.0, "paused");
    assert_eq!(handle.time(), t, "time stands still");
    handle.pause(false);
    play(&mut sound);
    assert!(handle.time() > t, "going on");
    handle.stop(0.005);
    play(&mut sound);
    assert!(sound.finished() && handle.finished(), "stopped");

    // With a length: done when it's played it, unless looping.
    let p = program(text_with_length());
    let Ok((mut sound, handle)) = SynthData::new(p.clone()).into_sound() else {
        unreachable!("it starts");
    };
    for _ in 0..30 {
        play(&mut sound);
    }
    assert!(handle.finished());
    let Ok((mut sound, handle)) = SynthData::new(p).looping(true).into_sound() else {
        unreachable!("it starts");
    };
    for _ in 0..30 {
        play(&mut sound);
    }
    assert!(
        !handle.finished() && handle.time() < 0.25,
        "{}",
        handle.time()
    );
}

/// The V8 is louder and brighter with the throttle open, and higher with the revs.
#[test]
fn the_v8_answers_its_revs_and_throttle() {
    let p = program(PRESETS[0].1);
    let at = |rpm: f32, throttle: f32| {
        let mut v = Voice::new(p.clone());
        v.jump(0, rpm);
        v.jump(1, throttle);
        let s = v.render(RATE, 0.5);
        let s = &s[RATE as usize / 10..];
        // Brightness: how much of it is change from one sample to the next.
        let bright = rms(&s.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()) / rms(s);
        (rms(s), bright, peak(s))
    };
    let idle = at(900.0, 0.0);
    let pulling = at(4000.0, 1.0);
    let screaming = at(8500.0, 1.0);
    let lifting = at(8500.0, 0.0);
    for (name, (_, _, p)) in [("idle", idle), ("pull", pulling), ("scream", screaming)] {
        assert!(p < 1.0, "{name} doesn't clip: {p}");
    }
    assert!(idle.0 > 0.03, "heard at idle: {}", idle.0);
    assert!(
        pulling.0 > idle.0 * 1.3,
        "louder pulling: {pulling:?} {idle:?}"
    );
    assert!(
        screaming.1 > idle.1,
        "brighter high: {screaming:?} {idle:?}"
    );
    assert!(
        lifting.0 < screaming.0,
        "quieter off the throttle: {lifting:?}"
    );
    // A backfire is heard over it.
    let mut v = Voice::new(p.clone());
    v.jump(0, 6000.0);
    let quiet = peak(&v.render(RATE, 0.2));
    v.trigger(p.event("backfire").unwrap_or(0));
    let bang = peak(&v.render(RATE, 0.05));
    assert!(bang > quiet * 1.5, "{bang} over {quiet}");
}

/// The share of a sound's energy at each frequency, 25 Hz apart up to 12 kHz (Goertzel on
/// overlapping Hann windows).
fn spectrum(s: &[f32]) -> Vec<(f32, f32)> {
    let n = 4096;
    let mut out: Vec<(f32, f32)> = (1..480).map(|k| (k as f32 * 25.0, 0.0)).collect();
    let mut start = 0;
    while start + n <= s.len() {
        let w: Vec<f32> = (0..n)
            .map(|i| {
                s[start + i] * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos())
            })
            .collect();
        for (f, p) in out.iter_mut() {
            let c = 2.0 * (std::f32::consts::TAU * *f / RATE as f32).cos();
            let (mut a, mut b) = (0.0f32, 0.0f32);
            for x in &w {
                let y = x + c * a - b;
                b = a;
                a = y;
            }
            *p += a * a + b * b - c * a * b;
        }
        start += n / 2;
    }
    let total: f32 = out.iter().map(|x| x.1).sum::<f32>().max(1e-20);
    out.iter().map(|&(f, p)| (f, p / total)).collect()
}

/// The V8 doesn't sound made: no fizz on top at the limiter (distortion over a resonance), no
/// pure tones standing out of it (every firing alike, a whistling filter), no hiss under it
/// (its firings' noise run together: a vacuum cleaner), and brighter as the revs rise.
#[test]
fn the_v8_sounds_like_an_engine_not_a_synth() {
    let p = program(PRESETS[0].1);
    let at = |rpm: f32| {
        let mut v = Voice::new(p.clone());
        v.jump(0, rpm);
        v.jump(1, 1.0);
        v.render(RATE, 0.3);
        spectrum(&v.render(RATE, 1.0))
    };
    let centroid = |sp: &[(f32, f32)]| sp.iter().map(|x| x.0 * x.1).sum::<f32>();
    let (mid, top) = (at(6000.0), at(8500.0));
    let above =
        |sp: &[(f32, f32)], hz: f32| sp.iter().filter(|x| x.0 > hz).map(|x| x.1).sum::<f32>();
    assert!(
        above(&top, 4000.0) < 0.02,
        "fizz at the limiter: {}",
        above(&top, 4000.0)
    );
    assert!(centroid(&top) > centroid(&mid), "brighter as it revs");
    // Not a hiss: its cycle's harmonics (two turns of the crank: rpm / 120 apart) well over
    // what's between them, 100 Hz to 3 kHz, in dB.
    let harmonics_over_noise = |sp: &[(f32, f32)], rpm: f32| {
        let (mut on, mut off) = (0.0f32, 0.0f32);
        for &(f, p) in sp.iter().filter(|x| (100.0..=3000.0).contains(&x.0)) {
            let k = (f / (rpm / 120.0)).fract();
            if !(0.1..=0.9).contains(&k) {
                on += p;
            } else if (k - 0.5).abs() < 0.1 {
                off += p;
            }
        }
        10.0 * (on / off.max(1e-20)).log10()
    };
    let (m, t) = (
        harmonics_over_noise(&mid, 6000.0),
        harmonics_over_noise(&top, 8500.0),
    );
    assert!(m > 15.0 && t > 5.0, "a hiss under it: {m:.1} dB, {t:.1} dB");
    for sp in [&mid, &top] {
        // Above 1 kHz, no bin more than 25 dB over its neighbourhood's (±400 Hz) median.
        for i in 40..sp.len() - 16 {
            let mut near: Vec<f32> = sp[i - 16..=i + 16].iter().map(|x| x.1).collect();
            near.sort_by(f32::total_cmp);
            let db = 10.0 * (sp[i].1 / near[near.len() / 2].max(1e-20)).log10();
            assert!(
                db < 25.0,
                "a tone at {} Hz, {db:.0} dB over what's round it",
                sp[i].0
            );
        }
    }
}

/// A pitch that isn't a number (a script's 0/0) leaves the synth playing as it was.
#[test]
fn pitches_that_are_not_numbers_are_kept_out() {
    let p = program(r#"Synth(nodes: [("x", Osc(wave: Sine, freq: "220"))], output: "x")"#);
    let data = SynthData::new(p).pitch(f32::NAN);
    assert_eq!(data.pitch, 1.0);
    let Ok((_, handle)) = data.pitch(2.0).into_sound() else {
        unreachable!()
    };
    handle.set_pitch(f32::NAN);
    handle.set_pitch(f32::INFINITY);
    assert_eq!(load(&handle.shared.pitch), 2.0);
}
