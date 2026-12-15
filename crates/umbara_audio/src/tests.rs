use super::*;
use kira::backend::mock::MockBackendSettings;
use umbara_scene::components::{AudioClipRef, Transform};
use umbara_scene::components::{ReverbZone, Spatialization};

const RATE: u32 = 8000;

/// A WAV file: `seconds` of a 440 Hz tone, mono, 16-bit.
fn beep(seconds: f32) -> Arc<Vec<u8>> {
    let n = (RATE as f32 * seconds) as u32;
    let mut w = Vec::new();
    let data_len = n * 2;
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let v = ((t * 440.0 * std::f32::consts::TAU).sin() * 12000.0) as i16;
        w.extend_from_slice(&v.to_le_bytes());
    }
    Arc::new(w)
}

fn audio() -> Audio<MockBackend> {
    Audio::with_settings(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: RATE },
        ..Default::default()
    })
}

/// Lets the (mock) sound device play `blocks` × 128 samples.
fn run(a: &mut Audio<MockBackend>, blocks: usize) {
    let Some(b) = a.backend_mut() else {
        unreachable!("the mock backend starts");
    };
    for _ in 0..blocks {
        b.on_start_processing();
        b.process();
    }
}

fn scene_with_source(play_on_start: bool, looping: bool) -> (Scene, Entity) {
    let mut scene = Scene::default_3d("t");
    let e = scene.spawn("Speaker", None);
    scene.set_transform(e, Transform::from_position(Vec3::new(3.0, 0.0, 0.0)));
    scene.insert(
        e,
        AudioSource {
            clip: AudioClipRef::new("beep"),
            play_on_start,
            looping,
            spatial: true,
            ..Default::default()
        },
    );
    (scene, e)
}

#[test]
fn sources_play_on_start_and_stop_when_done() {
    let (scene, e) = scene_with_source(true, false);
    let mut a = audio();
    assert!(a.error().is_none());
    let mut asked = Vec::new();
    let mut clips = |g: &str| {
        asked.push(g.to_owned());
        (g == "beep").then(|| beep(0.25))
    };
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e), "playing on start");
    assert_eq!(a.playing_in(&scene), HashSet::from([scene.id(e)]));
    // A quarter of a second is 2000 samples: 16 blocks of 128.
    run(&mut a, 24);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(e), "it ended");
    assert_eq!(asked, ["beep"], "the clip was read once");
}

#[test]
fn scripts_play_stop_pause_and_resume() {
    let (mut scene, e) = scene_with_source(false, true);
    let id = scene.id(e);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(0.25));
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(e), "not on start");
    a.update(&scene, vec![AudioCommand::Play(id)], &mut clips);
    run(&mut a, 40);
    assert!(a.is_playing(e), "looping, still going");
    a.update(&scene, vec![AudioCommand::Pause(id)], &mut clips);
    run(&mut a, 2);
    assert!(!a.is_playing(e), "paused");
    a.update(&scene, vec![AudioCommand::Resume(id)], &mut clips);
    run(&mut a, 2);
    assert!(a.is_playing(e), "going on");
    a.update(&scene, vec![AudioCommand::Stop(id)], &mut clips);
    run(&mut a, 2);
    assert!(!a.is_playing(e), "stopped");
    // One-shots play over it and are forgotten when done.
    a.update(
        &scene,
        vec![AudioCommand::OneShot {
            clip: "beep".into(),
            from: Some(id),
            at: None,
            volume: 0.5,
            pitch: 1.0,
            params: Vec::new(),
        }],
        &mut clips,
    );
    assert_eq!(a.one_shots(), 1);
    run(&mut a, 24);
    a.update(&scene, Vec::new(), &mut clips);
    assert_eq!(a.one_shots(), 0);
    // A source that goes away stops.
    a.update(&scene, vec![AudioCommand::Play(id)], &mut clips);
    scene.despawn(e);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(e));
}

#[test]
fn streaming_sources_play_and_stop() {
    let (mut scene, e) = scene_with_source(false, true);
    let Some(mut s) = scene.get::<AudioSource>(e) else {
        unreachable!()
    };
    s.streaming = true;
    scene.insert(e, s);
    let id = scene.id(e);
    let mut a = audio();
    let mut asked = 0;
    let mut clips = |g: &str| {
        asked += 1;
        (g == "beep").then(|| beep(0.25))
    };
    a.update(&scene, vec![AudioCommand::Play(id)], &mut clips);
    run(&mut a, 4);
    assert!(a.is_playing(e), "streaming");
    a.update(&scene, vec![AudioCommand::Stop(id)], &mut clips);
    run(&mut a, 4);
    assert!(!a.is_playing(e), "stopped");
    assert!(a.take_warnings().is_empty());
    assert_eq!(asked, 1, "read as a file, not decoded beforehand");
}

#[test]
fn unreadable_clips_are_reported_once_and_stay_silent() {
    let (scene, e) = scene_with_source(true, false);
    let mut a = audio();
    let mut clips = |_: &str| Some(Arc::new(b"not a sound".to_vec()));
    a.update(&scene, Vec::new(), &mut clips);
    a.update(&scene, vec![AudioCommand::Play(scene.id(e))], &mut clips);
    assert!(!a.is_playing(e));
    assert_eq!(a.take_warnings().len(), 1);
    assert!(a.take_warnings().is_empty());
}

#[test]
fn clips_sum_up_as_waveforms_and_play_on_their_own() {
    let clip = beep(0.5);
    let Ok(w) = waveform(&clip, 50) else {
        unreachable!("decoded");
    };
    assert_eq!(w.peaks.len(), 50);
    assert!((w.seconds - 0.5).abs() < 0.01, "{}", w.seconds);
    assert_eq!(w.sample_rate, RATE);
    let loudest = w.peaks.iter().fold(0.0f32, |a, &b| a.max(b));
    assert!((loudest - 12000.0 / 32768.0).abs() < 0.02, "{loudest}");
    assert!(waveform(b"not audio", 10).is_err());

    let mut p = ClipPreview::<MockBackend>::with_settings(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: RATE },
        ..Default::default()
    });
    assert_eq!(p.position(), None);
    assert_eq!(p.play(&clip), Ok(()));
    if let Some(b) = p.backend_mut() {
        for _ in 0..10 {
            b.on_start_processing();
            b.process();
        }
    }
    assert!(p.position().is_some_and(|s| s > 0.0), "{:?}", p.position());
    p.stop();
    assert_eq!(p.position(), None);
    assert!(p.play(b"not audio").is_err());
}

#[test]
fn volumes_become_decibels() {
    assert_eq!(decibels(1.0).0, 0.0);
    assert!((decibels(0.5).0 + 6.02).abs() < 0.01);
    assert_eq!(decibels(0.0), Decibels::SILENCE);
}

/// Sources play on their bus: while time stands still effects pause and music goes on; a
/// fade out ends in a stop; a bus's volume changes over time.
#[test]
fn buses_pause_with_time_and_fades_stop() {
    let (mut scene, fx) = scene_with_source(true, true);
    let music = scene.spawn("Music", None);
    scene.insert(
        music,
        AudioSource {
            clip: AudioClipRef::new("beep"),
            looping: true,
            bus: AudioBus::Music,
            ..Default::default()
        },
    );
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 8);
    let at = |a: &Audio<MockBackend>, e| a.position(e).unwrap_or(-1.0);
    let (fx0, music0) = (at(&a, fx), at(&a, music));
    assert!(fx0 > 0.0 && music0 > 0.0, "both play");
    a.set_time_scale(0.0);
    assert!(a.frozen());
    run(&mut a, 8);
    assert!(
        (at(&a, fx) - fx0).abs() < 0.02,
        "effects wait: {fx0} → {}",
        at(&a, fx)
    );
    assert!(at(&a, music) > music0 + 0.05, "music goes on");
    a.set_time_scale(1.0);
    run(&mut a, 8);
    assert!(at(&a, fx) > fx0 + 0.05, "effects go on again");
    // Fading out: silent over a tenth of a second, then stopped.
    let id = scene.id(fx);
    let fade = AudioCommand::Fade {
        id,
        to: 0.0,
        seconds: 0.1,
        stop: true,
    };
    a.update(&scene, vec![fade], &mut clips);
    assert!(a.is_playing(fx), "still fading");
    run(&mut a, 16);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(fx), "stopped once silent");
    // In again, and a bus turned down: nothing breaks, it plays.
    let bus = AudioCommand::Bus {
        bus: AudioBus::Music,
        volume: 0.2,
        seconds: 0.5,
    };
    a.update(&scene, vec![AudioCommand::FadeIn(id, 0.2), bus], &mut clips);
    run(&mut a, 4);
    assert!(a.is_playing(fx) && a.is_playing(music));
}

/// Scripts read where a source is in its clip and how long the clip is, and move it; buses'
/// filters and reverb change as asked (and the sound goes on).
#[test]
fn sources_seek_and_buses_take_effects() {
    use umbara_scene::audio::BusFilter;
    let (scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 10);
    let Some(&(at, length)) = a.times_in(&scene).get(&id) else {
        unreachable!("it plays");
    };
    assert!((length - 1.0).abs() < 1e-3, "{length}");
    assert!(at > 0.1 && at < 0.3, "{at}");
    a.update(&scene, vec![AudioCommand::Seek(id, 0.75)], &mut clips);
    run(&mut a, 2);
    let at = a.times_in(&scene).get(&id).map_or(0.0, |t| t.0);
    assert!(at > 0.74 && at < 0.85, "{at}");
    a.update(
        &scene,
        vec![
            AudioCommand::BusFilter {
                bus: AudioBus::Effects,
                filter: BusFilter::LowPass,
                cutoff: 500.0,
                resonance: 0.2,
                seconds: 0.1,
            },
            AudioCommand::BusReverb {
                bus: AudioBus::Effects,
                mix: 0.4,
                room: 0.7,
                damping: 0.3,
                seconds: 0.0,
            },
        ],
        &mut clips,
    );
    run(&mut a, 20);
    assert!(a.is_playing(e));
    a.update(
        &scene,
        vec![AudioCommand::BusFilter {
            bus: AudioBus::Effects,
            filter: BusFilter::Off,
            cutoff: 0.0,
            resonance: 0.0,
            seconds: 0.0,
        }],
        &mut clips,
    );
    run(&mut a, 2);
    assert!(a.is_playing(e));
}

/// A synth with a parameter and an event; `length` makes it end by itself.
fn synth_file(length: Option<f32>) -> Arc<Vec<u8>> {
    let length = length.map_or(String::new(), |l| format!(", length: {l}"));
    Arc::new(
        format!(
            r#"// A hum.
Synth(
    params: [(name: "pitch", value: 220, min: 50, max: 2000)],
    nodes: [
        ("hum", Osc(wave: Saw, freq: "pitch")),
        ("hit", Envelope(decay: 0.05, sustain: 0, trigger: "hit")),
    ],
    output: "hum * 0.2 + hit"{length},
)"#
        )
        .into_bytes(),
    )
}

/// The synth playing from `e`'s Audio Source.
fn synth_of(a: &Audio<MockBackend>, e: Entity) -> Option<&SynthHandle> {
    a.sources.get(&e)?.sound.as_ref()?.synth()
}

#[test]
fn audio_sources_play_synths_scripts_move() {
    let (scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = audio();
    let hum = synth_file(None);
    let mut clips = |g: &str| (g == "beep").then(|| hum.clone());
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e), "a synth plays on start like any clip");
    run(&mut a, 10);
    assert!(a.is_playing(e), "until it's stopped");
    let commands = vec![
        AudioCommand::SetParam {
            id,
            name: "pitch".into(),
            value: 440.0,
        },
        AudioCommand::Trigger {
            id,
            name: "hit".into(),
        },
    ];
    a.update(&scene, commands, &mut clips);
    assert_eq!(synth_of(&a, e).and_then(|h| h.get("pitch")), Some(440.0));
    assert!(a.take_warnings().is_empty());
    // Mistakes are told, once.
    for _ in 0..3 {
        let commands = vec![
            AudioCommand::SetParam {
                id,
                name: "pich".into(),
                value: 1.0,
            },
            AudioCommand::Trigger {
                id,
                name: "boom".into(),
            },
        ];
        a.update(&scene, commands, &mut clips);
    }
    let w = a.take_warnings();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("no parameter \"pich\""), "{w:?}");
    assert!(w[1].contains("no event \"boom\""), "{w:?}");
    // A parameter set outlasts the sound: played again, it starts there.
    a.update(&scene, vec![AudioCommand::Play(id)], &mut clips);
    assert_eq!(synth_of(&a, e).and_then(|h| h.get("pitch")), Some(440.0));
    // Pause, resume, stop: as a clip.
    a.update(&scene, vec![AudioCommand::Pause(id)], &mut clips);
    assert!(!a.is_playing(e));
    a.update(&scene, vec![AudioCommand::Resume(id)], &mut clips);
    assert!(a.is_playing(e));
    a.update(&scene, vec![AudioCommand::Stop(id)], &mut clips);
    run(&mut a, 2);
    assert!(!a.is_playing(e), "stopped");
    assert_eq!(a.times_in(&scene).get(&id), None);
}

/// A fade goes on over its time while the source's pitch changes every frame (an engine's
/// hum following its revs); a new volume meanwhile gets there when the fade ends.
#[test]
fn fades_go_on_while_other_settings_change() {
    let (mut scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = audio();
    let hum = synth_file(None);
    let mut clips = |g: &str| (g == "beep").then(|| hum.clone());
    a.update(&scene, Vec::new(), &mut clips);
    let fade = AudioCommand::Fade {
        id,
        to: 0.5,
        seconds: 2.0,
        stop: false,
    };
    a.update(&scene, vec![fade], &mut clips);
    let volume = |a: &Audio<MockBackend>| synth_of(a, e).map(SynthHandle::volume);
    assert_eq!(volume(&a), Some((0.5, 2.0)));
    let Some(mut s) = scene.get::<AudioSource>(e) else {
        unreachable!("it has its source");
    };
    for pitch in [1.1, 1.2, 1.3] {
        s.pitch = pitch;
        scene.insert(e, s.clone());
        a.update(&scene, Vec::new(), &mut clips);
        assert_eq!(volume(&a), Some((0.5, 2.0)), "pitch {pitch}");
    }
    // Turned down halfway through: half the fade's share, by when the fade ends.
    s.volume = 0.5;
    scene.insert(e, s);
    a.update(&scene, Vec::new(), &mut clips);
    let Some((to, seconds)) = volume(&a) else {
        unreachable!("it plays");
    };
    assert_eq!(to, 0.25);
    assert!(seconds > 1.5 && seconds <= 2.0, "{seconds}");
}

#[test]
fn synths_with_a_length_end_and_play_once() {
    let (scene, e) = scene_with_source(true, false);
    let mut a = audio();
    let blip = synth_file(Some(0.1));
    let endless = synth_file(None);
    let mut clips = |g: &str| match g {
        "beep" => Some(blip.clone()),
        "hum" => Some(endless.clone()),
        _ => None,
    };
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e));
    let times = a.times_in(&scene);
    let length = times.get(&scene.id(e)).map_or(0.0, |t| t.1);
    assert!((length - 0.1).abs() < 1e-6, "its length: {length}");
    // 0.1 s at 8 kHz: 800 samples, 7 blocks.
    run(&mut a, 8);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(e), "it ended");
    let once = |clip: &str, params: Vec<(String, f32)>| AudioCommand::OneShot {
        clip: clip.into(),
        from: None,
        at: Some(Vec3::ONE),
        volume: 1.0,
        pitch: 1.0,
        params,
    };
    a.update(
        &scene,
        vec![once("beep", vec![("pitch".into(), 880.0)])],
        &mut clips,
    );
    assert_eq!(a.one_shots(), 1);
    run(&mut a, 8);
    a.update(&scene, Vec::new(), &mut clips);
    assert_eq!(a.one_shots(), 0, "done");
    // Without a length it would never end: refused, and told.
    a.update(&scene, vec![once("hum", Vec::new())], &mut clips);
    assert_eq!(a.one_shots(), 0);
    let w = a.take_warnings();
    assert!(w.len() == 1 && w[0].contains("no length"), "{w:?}");
}

#[test]
fn a_synth_starts_again_when_its_file_changes() {
    let (scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = audio();
    let mut file = synth_file(None);
    let mut reads = 0;
    a.update(&scene, Vec::new(), &mut |_| Some(file.clone()));
    a.update(
        &scene,
        vec![AudioCommand::SetParam {
            id,
            name: "pitch".into(),
            value: 330.0,
        }],
        &mut |_| Some(file.clone()),
    );
    run(&mut a, 4);
    let before = synth_of(&a, e).map(SynthHandle::time).unwrap_or(0.0);
    assert!(before > 0.0);
    // The same bytes (even read again): it goes on.
    a.update(&scene, Vec::new(), &mut |_| {
        reads += 1;
        Some(Arc::new(file.as_ref().clone()))
    });
    assert!(reads > 0);
    assert!(synth_of(&a, e).is_some_and(|h| h.time() >= before));
    // Changed: from the new file, with what scripts set.
    file = Arc::new(
        String::from_utf8_lossy(&file)
            .replace("Saw", "Square")
            .into_bytes(),
    );
    a.update(&scene, Vec::new(), &mut |_| Some(file.clone()));
    let h = synth_of(&a, e);
    assert!(h.is_some_and(|h| h.time() == 0.0), "started again");
    assert_eq!(h.and_then(|h| h.get("pitch")), Some(330.0));
    assert!(a.is_playing(e));
    // Broken: told, and silent until it's mended.
    let broken = Arc::new(b"Synth(nodes: [".to_vec());
    a.update(&scene, Vec::new(), &mut |_| Some(broken.clone()));
    assert!(!a.is_playing(e));
    let w = a.take_warnings();
    assert!(
        w.len() == 1 && w[0].contains("A synth (beep) can't be read"),
        "{w:?}"
    );
    a.update(&scene, Vec::new(), &mut |_| Some(broken.clone()));
    assert!(!a.is_playing(e));
    a.update(&scene, Vec::new(), &mut |_| Some(file.clone()));
    assert!(a.is_playing(e), "mended: playing again");
}

#[test]
fn streaming_sources_play_synths_too() {
    let mut scene = Scene::default_3d("t");
    let e = scene.spawn("Wind", None);
    scene.insert(
        e,
        AudioSource {
            clip: AudioClipRef::new("wind"),
            play_on_start: true,
            streaming: true,
            ..Default::default()
        },
    );
    let mut a = audio();
    let file = synth_file(None);
    a.update(&scene, Vec::new(), &mut |_| Some(file.clone()));
    assert!(a.is_playing(e));
    assert!(synth_of(&a, e).is_some());
    assert!(a.take_warnings().is_empty());
}

#[test]
fn synths_are_drawn_and_previewed() {
    let blip = synth_file(Some(0.5));
    let Ok(w) = waveform(&blip, 50) else {
        unreachable!("read");
    };
    assert_eq!(w.peaks.len(), 50);
    assert_eq!(w.seconds, 0.5);
    assert!(w.peaks.iter().all(|p| *p > 0.1), "{:?}", w.peaks);
    let Ok(w) = waveform(&synth_file(None), 10) else {
        unreachable!("read");
    };
    assert_eq!(
        w.seconds, SYNTH_PREVIEW_SECONDS,
        "endless: two seconds of it"
    );
    assert!(waveform(b"Synth(nodes: [], output: 0)", 10).is_err());
    // One that plays a recording finds it through the clips given.
    let sampled = br#"Synth(nodes: [("s", Sample(clip: "beep"))], output: "s")"#;
    assert!(waveform(sampled, 10).is_err());
    let beeped = waveform_with(sampled, 10, &mut |g| (g == "beep").then(|| beep(0.1)));
    assert!(beeped.is_ok_and(|w| w.peaks.iter().any(|p| *p > 0.3)));

    let mut p = ClipPreview::<MockBackend>::with_settings(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: RATE },
        ..Default::default()
    });
    assert_eq!(p.play(&synth_file(None)), Ok(()));
    if let Some(b) = p.backend_mut() {
        for _ in 0..200 {
            b.on_start_processing();
            b.process();
        }
    }
    // 200 blocks of 128 at 8 kHz: 3.2 s, going round its two seconds.
    assert!(
        p.position().is_some_and(|s| (s - 1.2).abs() < 0.05),
        "{:?}",
        p.position()
    );
    p.stop();
    assert_eq!(p.position(), None);
}

/// Another scene in place of the last: after `reset`, a source on an entity with the same
/// number as one of the last scene's (a new world numbers its entities from the start again)
/// is a new one: it plays on start, its own clip.
#[test]
fn sources_of_another_scene_start_as_new() {
    let (scene, e) = scene_with_source(true, true);
    let mut a = audio();
    let other = synth_file(None);
    let mut clips = |g: &str| match g {
        "beep" => Some(beep(5.0)),
        "hum" => Some(other.clone()),
        _ => None,
    };
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e));
    // The next scene: its first source on the same entity, another clip, not looping.
    let mut next = Scene::default_3d("next");
    let f = next.spawn("Synth", None);
    assert_eq!(f, e, "the same number in the new world");
    next.insert(
        f,
        AudioSource {
            clip: AudioClipRef::new("hum"),
            play_on_start: true,
            ..Default::default()
        },
    );
    a.reset(&scene);
    a.update(&next, Vec::new(), &mut clips);
    assert!(a.is_playing(f), "plays on start");
    assert!(synth_of(&a, f).is_some(), "its own clip (the synth)");
}

/// Music on an entity that lives on into the next scene (`Scene.dont_destroy`) plays on
/// through the change, from where it was; the other sources stop.
#[test]
fn sources_that_live_on_play_on_in_the_next_scene() {
    let (mut scene, _) = scene_with_source(true, true);
    let music = scene.spawn("Music", None);
    scene.insert(
        music,
        AudioSource {
            clip: AudioClipRef::new("beep"),
            looping: true,
            bus: AudioBus::Music,
            ..Default::default()
        },
    );
    scene.insert(music, umbara_scene::Persistent);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(2.0));
    // Started by a script (not on start).
    a.update(
        &scene,
        vec![AudioCommand::Play(scene.id(music))],
        &mut clips,
    );
    run(&mut a, 20);
    let before = a.position(music).unwrap_or(0.0);
    assert!(before > 0.2, "{before}");
    // The change: the music moves into the next scene, the rest is let go.
    a.reset(&scene);
    let mut next = Scene::default_3d("next");
    let Some(&music) = scene.move_into(&[music], &mut next).first() else {
        unreachable!("it lives on");
    };
    a.update(&next, Vec::new(), &mut clips);
    run(&mut a, 4);
    a.update(&next, Vec::new(), &mut clips);
    assert!(a.is_playing(music), "playing on");
    let now = a.position(music).unwrap_or(0.0);
    assert!(now > before, "from where it was: {before} → {now}");
    assert_eq!(a.sources.len(), 1, "the rest forgotten");
    assert_eq!(a.playing_in(&next), HashSet::from([next.id(music)]));
}

/// Many spatial sources on one bus: each has its own placed track (kira's default room for
/// 128 left the rest unplaced).
#[test]
fn every_spatial_source_is_placed() {
    let mut scene = Scene::default_3d("t");
    let mut sources = Vec::new();
    for i in 0..200 {
        let e = scene.spawn("Speaker", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(i as f32, 0.0, 0.0)));
        scene.insert(
            e,
            AudioSource {
                clip: AudioClipRef::new("beep"),
                spatial: true,
                ..Default::default()
            },
        );
        sources.push(e);
    }
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(0.25));
    a.update(&scene, Vec::new(), &mut clips);
    let placed = sources
        .iter()
        .filter(|e| a.sources.get(e).is_some_and(|s| s.track.is_some()))
        .count();
    assert_eq!(placed, sources.len());
}

/// A playing source moved to another bus, or given other distances, plays on from where it
/// was (it was stopped); a paused one stays paused.
#[test]
fn sources_play_on_through_a_new_bus_or_distances() {
    let (mut scene, e) = scene_with_source(true, true);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(2.0));
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 20);
    let before = a.position(e).unwrap_or(0.0);
    assert!(before > 0.2, "{before}");
    let mut s = scene.get::<AudioSource>(e).unwrap_or_default();
    s.min_distance = 3.0;
    s.max_distance = 30.0;
    scene.insert(e, s.clone());
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 4);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e), "playing on with other distances");
    let now = a.position(e).unwrap_or(0.0);
    assert!(now > before, "from where it was: {before} → {now}");
    s.bus = AudioBus::Voice;
    scene.insert(e, s.clone());
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 4);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e), "playing on on its new bus");
    assert!(a.position(e).unwrap_or(0.0) > now);
    // Paused, then moved: still paused, where it was.
    let id = scene.id(e);
    a.update(&scene, vec![AudioCommand::Pause(id)], &mut clips);
    run(&mut a, 4);
    let paused_at = a.position(e).unwrap_or(0.0);
    s.bus = AudioBus::Effects;
    scene.insert(e, s);
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 4);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!a.is_playing(e), "still paused");
    // Resumed, it goes on from where it was paused.
    a.update(&scene, vec![AudioCommand::Resume(id)], &mut clips);
    run(&mut a, 4);
    assert!(a.is_playing(e));
    let resumed_at = a.position(e).unwrap_or(0.0);
    assert!(
        resumed_at > paused_at && resumed_at < paused_at + 0.2,
        "{paused_at} → {resumed_at}"
    );
}

/// Stopping and pausing fade over a few milliseconds instead of cutting the wave (a click):
/// at 48 kHz, a block of 128 samples in, the sound is still going silent.
#[test]
fn stops_and_pauses_fade_out_without_a_click() {
    let (scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = Audio::with_settings(AudioManagerSettings {
        backend_settings: MockBackendSettings {
            sample_rate: 48_000,
        },
        ..Default::default()
    });
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(&scene, Vec::new(), &mut clips);
    run(&mut a, 4);
    let state = |a: &Audio<MockBackend>| a.sources[&e].sound.as_ref().map(Playing::state);
    a.update(&scene, vec![AudioCommand::Pause(id)], &mut clips);
    run(&mut a, 1);
    assert_eq!(state(&a), Some(PlaybackState::Pausing));
    run(&mut a, 8);
    assert_eq!(state(&a), Some(PlaybackState::Paused));
    a.update(&scene, vec![AudioCommand::Resume(id)], &mut clips);
    run(&mut a, 8);
    a.update(&scene, vec![AudioCommand::Stop(id)], &mut clips);
    run(&mut a, 1);
    assert_eq!(state(&a), Some(PlaybackState::Stopping));
    run(&mut a, 8);
    assert_eq!(state(&a), Some(PlaybackState::Stopped));
}

/// Values that aren't numbers (a script's 0/0) don't reach kira: the source plays on as
/// before, and changes over an endless time don't panic.
#[test]
fn values_that_are_not_numbers_are_kept_out() {
    let (mut scene, e) = scene_with_source(true, true);
    let id = scene.id(e);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(&scene, Vec::new(), &mut clips);
    let mut s = scene.get::<AudioSource>(e).unwrap_or_default();
    s.pitch = f32::NAN;
    s.volume = f32::NAN;
    s.min_distance = f32::NAN;
    s.max_distance = f32::INFINITY;
    scene.insert(e, s.clone());
    let applied = Applied::of(&s);
    assert_eq!((applied.volume, applied.pitch), (0.0, 1.0));
    assert!(applied.distances.0.is_finite() && applied.distances.1.is_finite());
    let commands = vec![
        AudioCommand::Bus {
            bus: AudioBus::Effects,
            volume: f32::NAN,
            seconds: f32::INFINITY,
        },
        AudioCommand::BusFilter {
            bus: AudioBus::Effects,
            filter: umbara_scene::audio::BusFilter::LowPass,
            cutoff: f32::NAN,
            resonance: f32::NAN,
            seconds: f32::NAN,
        },
        AudioCommand::Fade {
            id,
            to: f32::NAN,
            seconds: f32::INFINITY,
            stop: false,
        },
        AudioCommand::OneShot {
            clip: "beep".into(),
            from: None,
            at: Some(Vec3::NAN),
            volume: f32::NAN,
            pitch: f32::NAN,
            params: Vec::new(),
        },
    ];
    a.update(&scene, commands, &mut clips);
    run(&mut a, 8);
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.is_playing(e));
    assert_eq!(a.one_shots(), 1);
}

/// Clips a scene didn't play are let go when the one after it begins; those it played are
/// kept for the next.
#[test]
fn clips_of_scenes_before_last_are_let_go() {
    let (scene, _) = scene_with_source(true, false);
    let mut a = audio();
    let mut clips = |g: &str| matches!(g, "beep" | "boop").then(|| beep(0.1));
    a.update(&scene, Vec::new(), &mut clips);
    assert!(a.clips.contains_key("beep"));
    // The next scene plays another clip.
    a.reset(&scene);
    let mut next = Scene::default_3d("next");
    let f = next.spawn("Speaker", None);
    next.insert(
        f,
        AudioSource {
            clip: AudioClipRef::new("boop"),
            play_on_start: true,
            ..Default::default()
        },
    );
    a.update(&next, Vec::new(), &mut clips);
    assert!(a.clips.contains_key("beep") && a.clips.contains_key("boop"));
    // And the one after it the same again: the first scene's clip goes.
    a.reset(&next);
    a.update(&next, Vec::new(), &mut clips);
    assert!(!a.clips.contains_key("beep") && a.clips.contains_key("boop"));
}

/// Puts the scene's listener (the main camera's) at `at`, turned by `turn`, hearing as
/// `spatialization` says.
fn listen(scene: &mut Scene, at: Vec3, turn: Quat, spatialization: Spatialization) -> Entity {
    let Some(e) = scene.find("Main Camera") else {
        unreachable!("a 3D scene has a camera");
    };
    scene.set_transform(
        e,
        Transform {
            position: at,
            rotation: turn,
            ..Default::default()
        },
    );
    scene.insert(
        e,
        AudioListener {
            spatialization,
            ..Default::default()
        },
    );
    e
}

/// The controls of `e`'s spatial source's effect.
fn control_of(a: &Audio<MockBackend>, e: Entity) -> Option<Arc<SpatialControl>> {
    Some(a.sources.get(&e)?.track.as_ref()?.control.clone())
}

/// A listener set to HRTF renders spatial sources binaurally, each told where it is from the
/// listener as the listener turns; placed one-shots too. Back to panning, kira pans them.
#[test]
fn listeners_hear_binaurally_where_sources_are() {
    let (mut scene, e) = scene_with_source(true, true);
    let listener = listen(&mut scene, Vec3::ZERO, Quat::IDENTITY, Spatialization::Hrtf);
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(&scene, Vec::new(), &mut clips);
    let Some(c) = control_of(&a, e) else {
        unreachable!("a spatial source has its effect");
    };
    assert!(c.hrtf(), "binaural");
    assert!(
        c.direction().abs_diff_eq(Vec3::X, 1e-5),
        "on the right: {}",
        c.direction()
    );
    // Turned to face it (its -Z towards +X): ahead.
    listen(
        &mut scene,
        Vec3::ZERO,
        Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
        Spatialization::Hrtf,
    );
    let shot = AudioCommand::OneShot {
        clip: "beep".into(),
        from: None,
        at: Some(Vec3::new(0.0, 0.0, -4.0)),
        volume: 1.0,
        pitch: 1.0,
        params: Vec::new(),
    };
    a.update(&scene, vec![shot], &mut clips);
    assert!(
        c.direction().abs_diff_eq(Vec3::NEG_Z, 1e-5),
        "ahead: {}",
        c.direction()
    );
    let one_shot = |a: &Audio<MockBackend>| {
        a.one_shots
            .first()
            .and_then(|(p, _)| p.as_ref())
            .map(|(p, _)| p.control.clone())
    };
    let Some(shot) = one_shot(&a) else {
        unreachable!("a placed one-shot has its effect");
    };
    assert!(shot.hrtf());
    assert!(
        shot.direction().abs_diff_eq(Vec3::NEG_X, 1e-5),
        "on the left: {}",
        shot.direction()
    );
    // The listener walks past it: it moves round to the back.
    scene.set_transform(
        listener,
        Transform {
            position: Vec3::new(0.0, 0.0, -8.0),
            rotation: Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
    );
    a.update(&scene, Vec::new(), &mut clips);
    assert!(
        shot.direction().abs_diff_eq(Vec3::X, 1e-5),
        "now on the right: {}",
        shot.direction()
    );
    // Panning again.
    listen(
        &mut scene,
        Vec3::ZERO,
        Quat::IDENTITY,
        Spatialization::Panning,
    );
    a.update(&scene, Vec::new(), &mut clips);
    assert!(!c.hrtf() && !shot.hrtf(), "panned");
    run(&mut a, 8);
    assert!(a.is_playing(e));
}

/// A scene with a camera and nothing else (no ground, no cube round the listener).
fn empty_scene() -> Scene {
    let mut scene = Scene::new("t");
    scene.spawn("Main Camera", None);
    scene
}

/// A source at `at` that asks to be muffled behind colliders.
fn occluded_source(scene: &mut Scene, at: Vec3) -> Entity {
    let e = scene.spawn("Speaker", None);
    scene.set_transform(e, Transform::from_position(at));
    scene.insert(
        e,
        AudioSource {
            clip: AudioClipRef::new("beep"),
            looping: true,
            spatial: true,
            occlusion: true,
            ..Default::default()
        },
    );
    e
}

/// A static box collider of `size` at `at`.
fn wall(scene: &mut Scene, at: Vec3, size: Vec3) -> Entity {
    use umbara_scene::components::Collider;
    let e = scene.spawn("Wall", None);
    scene.set_transform(e, Transform::from_position(at));
    scene.insert(
        e,
        Collider {
            fit_to_mesh: false,
            size,
            ..Default::default()
        },
    );
    e
}

/// `frames` frames of a sixtieth of a second: audio, then occlusion through `physics`.
fn occlude(
    a: &mut Audio<MockBackend>,
    scene: &Scene,
    physics: &umbara_physics::Physics,
    frames: usize,
) {
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    for _ in 0..frames {
        a.update(scene, Vec::new(), &mut clips);
        a.occlude(scene, 1.0 / 60.0, &mut |from, to, mask, skip| {
            physics.blocked(from, to, mask, skip)
        });
    }
}

/// A source behind a wall is muffled (a lower cutoff) and quieter; one in the open, one behind
/// a trigger, one behind a wall on a layer the listener leaves out and one inside its own
/// collider are clear. Half the strength, half as muffled.
#[test]
fn sources_behind_walls_are_muffled() {
    use umbara_scene::components::Collider;
    let mut scene = empty_scene();
    listen(
        &mut scene,
        Vec3::ZERO,
        Quat::IDENTITY,
        Spatialization::Panning,
    );
    let behind = occluded_source(&mut scene, Vec3::new(0.0, 0.0, -10.0));
    wall(
        &mut scene,
        Vec3::new(0.0, 0.0, -5.0),
        Vec3::new(20.0, 20.0, 0.5),
    );
    let open = occluded_source(&mut scene, Vec3::new(0.0, 0.0, 10.0));
    let near_trigger = occluded_source(&mut scene, Vec3::new(-10.0, 0.0, 0.0));
    let trigger = wall(
        &mut scene,
        Vec3::new(-5.0, 0.0, 0.0),
        Vec3::new(0.5, 20.0, 4.0),
    );
    scene.insert(
        trigger,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(0.5, 20.0, 4.0),
            is_trigger: true,
            ..Default::default()
        },
    );
    let past_layer = occluded_source(&mut scene, Vec3::new(10.0, 0.0, 0.0));
    let glass = wall(
        &mut scene,
        Vec3::new(5.0, 0.0, 0.0),
        Vec3::new(0.5, 20.0, 4.0),
    );
    scene.set_layer(glass, 3);
    let Some(camera) = scene.find("Main Camera") else {
        unreachable!();
    };
    if let Some(mut l) = scene.get::<AudioListener>(camera) {
        l.occlusion_mask = !(1 << 3);
        scene.insert(camera, l);
    }
    let boxed = occluded_source(&mut scene, Vec3::new(0.0, 10.0, 0.0));
    scene.insert(
        boxed,
        Collider {
            fit_to_mesh: false,
            size: Vec3::splat(2.0),
            ..Default::default()
        },
    );
    let mut physics = umbara_physics::Physics::default();
    physics.sync(&scene);
    let mut a = audio();
    for e in [behind, open, near_trigger, past_layer, boxed] {
        a.update(&scene, vec![AudioCommand::Play(scene.id(e))], &mut |g| {
            (g == "beep").then(|| beep(1.0))
        });
    }
    occlude(&mut a, &scene, &physics, 60);
    assert!(
        a.occlusion(behind) > 0.95,
        "behind the wall: {}",
        a.occlusion(behind)
    );
    for (name, e) in [
        ("in the open", open),
        ("behind a trigger", near_trigger),
        ("behind a wall on another layer", past_layer),
        ("inside its own collider", boxed),
    ] {
        assert!(a.occlusion(e) < 0.01, "{name}: {}", a.occlusion(e));
    }
    let heard = |e| {
        let o = a.occlusion(e);
        (
            spatial::occlusion_cutoff(o, 48_000.0),
            spatial::occlusion_gain(o),
        )
    };
    let (muffled, clear) = (heard(behind), heard(open));
    assert!(
        muffled.0 < 600.0 && clear.0 > 20_000.0,
        "cutoffs: {muffled:?}, {clear:?}"
    );
    assert!(muffled.1 < clear.1 * 0.3, "volumes: {muffled:?}, {clear:?}");
    // Half the strength: half as muffled.
    let Some(mut s) = scene.get::<AudioSource>(behind) else {
        unreachable!();
    };
    s.occlusion_strength = 0.5;
    scene.insert(behind, s);
    occlude(&mut a, &scene, &physics, 1);
    assert!(
        (a.occlusion(behind) - 0.5).abs() < 0.03,
        "{}",
        a.occlusion(behind)
    );
    // Out from behind the wall: it clears, gliding there.
    scene.set_transform(behind, Transform::from_position(Vec3::new(3.0, 0.0, 10.0)));
    occlude(&mut a, &scene, &physics, 2);
    let gliding = a.occlusion(behind);
    assert!(gliding > 0.05 && gliding < 0.45, "on its way: {gliding}");
    occlude(&mut a, &scene, &physics, 60);
    assert!(a.occlusion(behind) < 0.01);
}

/// Many occluded sources take turns: 16 cast their rays each frame, so all of them have
/// after three frames.
#[test]
fn occlusion_rays_are_spread_over_frames() {
    let mut scene = empty_scene();
    listen(
        &mut scene,
        Vec3::ZERO,
        Quat::IDENTITY,
        Spatialization::Panning,
    );
    wall(
        &mut scene,
        Vec3::new(0.0, 0.0, -5.0),
        Vec3::new(200.0, 20.0, 0.5),
    );
    let sources: Vec<Entity> = (0..40)
        .map(|i| occluded_source(&mut scene, Vec3::new(i as f32 - 20.0, 0.0, -10.0)))
        .collect();
    let mut physics = umbara_physics::Physics::default();
    physics.sync(&scene);
    let mut a = audio();
    let commands = sources
        .iter()
        .map(|&e| AudioCommand::Play(scene.id(e)))
        .collect();
    a.update(&scene, commands, &mut |g| (g == "beep").then(|| beep(1.0)));
    let mut rays = 0;
    let hidden = |a: &Audio<MockBackend>| {
        sources
            .iter()
            .filter(|e| a.sources.get(e).is_some_and(|s| s.hidden > 0.5))
            .count()
    };
    a.occlude(&scene, 1.0 / 60.0, &mut |from, to, mask, skip| {
        rays += 1;
        physics.blocked(from, to, mask, skip)
    });
    assert_eq!(rays, 64, "the budget");
    assert_eq!(hidden(&a), 16);
    occlude(&mut a, &scene, &physics, 1);
    assert_eq!(hidden(&a), 32);
    occlude(&mut a, &scene, &physics, 1);
    assert_eq!(hidden(&a), 40);
}

/// A reverb zone at `at`.
fn zone(scene: &mut Scene, at: Vec3, z: ReverbZone) -> Entity {
    let e = scene.spawn("Reverb", None);
    scene.set_transform(e, Transform::from_position(at));
    scene.insert(e, z);
    e
}

fn close(a: ReverbMix, b: ReverbMix) -> bool {
    (a.room - b.room).abs() < 1e-4
        && (a.damping - b.damping).abs() < 1e-4
        && (a.wet - b.wet).abs() < 1e-4
}

/// Inside a zone, its reverb; outside, fading over its blend distance; where zones overlap,
/// the higher priority blends over the lower by how much it counts there.
#[test]
fn reverb_zones_blend_where_the_listener_is() {
    use umbara_scene::components::{ReverbPreset, VolumeShape};
    let mut scene = empty_scene();
    let hall = ReverbZone {
        preset: ReverbPreset::Hall,
        wet: 0.5,
        size: Vec3::splat(10.0),
        blend_distance: 4.0,
        ..Default::default()
    };
    zone(&mut scene, Vec3::ZERO, hall);
    let inside = ReverbMix {
        room: 0.85,
        damping: 0.35,
        wet: 0.5,
    };
    assert!(close(reverb_at(&scene, Vec3::new(1.0, 2.0, 3.0)), inside));
    // 2 m outside its box (4 m of blending): three quarters of it.
    let near = reverb_at(&scene, Vec3::new(0.0, 0.0, -7.0));
    assert!(
        close(
            near,
            ReverbMix {
                wet: 0.375,
                ..inside
            }
        ),
        "{near:?}"
    );
    assert_eq!(
        reverb_at(&scene, Vec3::new(0.0, 0.0, -9.5)),
        ReverbMix::default()
    );
    // A cave of higher priority, overlapping it.
    let cave = ReverbZone {
        preset: ReverbPreset::Cave,
        wet: 0.8,
        priority: 1.0,
        shape: VolumeShape::Sphere,
        radius: 2.0,
        blend_distance: 2.0,
        ..Default::default()
    };
    let c = zone(&mut scene, Vec3::new(3.0, 0.0, 0.0), cave);
    let in_cave = ReverbMix {
        room: 0.92,
        damping: 0.2,
        wet: 0.8,
    };
    assert!(close(reverb_at(&scene, Vec3::new(3.0, 0.0, 0.0)), in_cave));
    // 1 m from the cave (3/4 of it) and from the hall (15/16 of it).
    let between = reverb_at(&scene, Vec3::new(6.0, 0.0, 0.0));
    let hall_there = ReverbMix {
        wet: 0.5 * 15.0 / 16.0,
        ..inside
    };
    let expected = ReverbMix {
        room: hall_there.room + (0.92 - hall_there.room) * 0.75,
        damping: hall_there.damping + (0.2 - hall_there.damping) * 0.75,
        wet: hall_there.wet + (0.8 - hall_there.wet) * 0.75,
    };
    assert!(close(between, expected), "{between:?} / {expected:?}");
    // Custom: its own room and damping. Disabled: none.
    let mut custom = cave;
    custom.preset = ReverbPreset::Custom;
    custom.room_size = 0.3;
    custom.damping = 0.9;
    scene.insert(c, custom);
    let own = reverb_at(&scene, Vec3::new(3.0, 0.0, 0.0));
    assert!((own.room - 0.3).abs() < 1e-4 && (own.damping - 0.9).abs() < 1e-4);
    custom.enabled = false;
    scene.insert(c, custom);
    assert!(close(reverb_at(&scene, Vec3::new(3.0, 0.0, 0.0)), inside));
}

/// The audio engine follows the listener: walking into a zone gives the shared reverb its
/// parameters, walking out takes it away; sources keep playing through it.
#[test]
fn the_listener_takes_the_reverb_of_its_zone() {
    use umbara_scene::components::ReverbPreset;
    let mut scene = empty_scene();
    let listener = listen(
        &mut scene,
        Vec3::new(0.0, 0.0, 30.0),
        Quat::IDENTITY,
        Spatialization::Panning,
    );
    let speaker = occluded_source(&mut scene, Vec3::new(2.0, 0.0, 0.0));
    zone(
        &mut scene,
        Vec3::ZERO,
        ReverbZone {
            preset: ReverbPreset::Cave,
            wet: 0.6,
            ..Default::default()
        },
    );
    let mut a = audio();
    let mut clips = |g: &str| (g == "beep").then(|| beep(1.0));
    a.update(
        &scene,
        vec![AudioCommand::Play(scene.id(speaker))],
        &mut clips,
    );
    assert_eq!(a.reverb(), ReverbMix::default(), "far from it: none");
    scene.set_transform(listener, Transform::from_position(Vec3::new(1.0, 0.0, 1.0)));
    a.update(&scene, Vec::new(), &mut clips);
    assert!(close(
        a.reverb(),
        ReverbMix {
            room: 0.92,
            damping: 0.2,
            wet: 0.6
        }
    ));
    run(&mut a, 20);
    assert!(a.is_playing(speaker));
    // A quieter send from the source, and the game's volume down: it plays on.
    let Some(mut s) = scene.get::<AudioSource>(speaker) else {
        unreachable!();
    };
    s.reverb_send = 0.2;
    scene.insert(speaker, s);
    a.update(&scene, Vec::new(), &mut clips);
    a.set_volume(0.5);
    run(&mut a, 4);
    assert!(a.is_playing(speaker));
    scene.set_transform(
        listener,
        Transform::from_position(Vec3::new(0.0, 0.0, 30.0)),
    );
    a.update(&scene, Vec::new(), &mut clips);
    assert_eq!(a.reverb().wet, 0.0, "out again");
}

/// Scenes saved before occlusion, binaural listening and reverb zones load as they were:
/// their sources unmuffled and sending to the reverb, their listeners panning.
#[test]
fn old_scenes_load_unchanged() {
    let mut scene = Scene::new("old");
    let e = scene.spawn("Speaker", None);
    scene.insert(
        e,
        AudioSource {
            clip: AudioClipRef::new("beep"),
            spatial: true,
            ..Default::default()
        },
    );
    scene.insert(e, AudioListener::default());
    let Ok(text) = scene.to_ron() else {
        unreachable!("it saves");
    };
    // As it was written before: without the new fields.
    let mut old = text.clone();
    for field in [
        "occlusion",
        "occlusion_strength",
        "reverb_send",
        "spatialization",
        "occlusion_mask",
    ] {
        old = old
            .lines()
            .filter(|l| !l.trim_start().starts_with(&format!("{field}:")))
            .collect::<Vec<_>>()
            .join("\n");
    }
    assert_ne!(old, text, "the new fields were saved");
    let Ok(loaded) = Scene::from_ron("old", &old) else {
        unreachable!("an old scene loads: {old}");
    };
    let Some(e) = loaded.find("Speaker") else {
        unreachable!();
    };
    assert_eq!(loaded.get::<AudioSource>(e), scene.get::<AudioSource>(e));
    let Some(s) = loaded.get::<AudioSource>(e) else {
        unreachable!();
    };
    assert!(!s.occlusion && s.occlusion_strength == 1.0 && s.reverb_send == 1.0);
    let Some(l) = loaded.get::<AudioListener>(e) else {
        unreachable!();
    };
    assert_eq!(l.spatialization, Spatialization::Panning);
    assert_eq!(l.occlusion_mask, u32::MAX);
}
