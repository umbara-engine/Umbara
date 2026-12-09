//! `bench`: a scene played as `run` plays it, drawn as the player draws it (two frames in
//! flight, the player's GPU device), and timed: where each frame's CPU time goes (scripts and
//! physics, building the frame, recording and sending it, waiting for the GPU), the GPU's time
//! pass by pass, and what was asked of the GPU (draws, state changes, triangles). To compare
//! the engine before and after a change, on the same scene and path.

use std::collections::HashSet;
use std::time::Instant;

use umbara_render::{DrawStats, PassStats, Renderer, Target, wgpu};
use umbara_runtime::frame::{self, FrameInput, FrameState};

use crate::args::Args;
use crate::frames::{device, parse_path, path_at, place_camera, screen_camera};
use crate::run::{edited_scene, input_at, parse_input, print_logs, provide, start};
use crate::session::{Session, open_first};

const USAGE: &str = "bench <project> [scene] [--frames N] [--warmup S] [--size WxH] \
                     [--camera PATH] [--input SPEC] [--edit FILE]... [--json FILE] [--serial] \
                     [--profile] [--fps N] [--track NAME]...";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["quiet", "serial", "profile"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, USAGE) {
        Ok(s) => s,
        Err(c) => return c,
    };
    match bench(&mut s, &args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// Milliseconds of each measured frame, by part.
#[derive(Default)]
struct Times {
    update: Vec<f32>,
    build: Vec<f32>,
    draw: Vec<f32>,
    wait: Vec<f32>,
    frame: Vec<f32>,
}

/// The mean, median and 90th percentile of `v`.
fn stat(v: &[f32]) -> (f32, f32, f32) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    let mean = s.iter().sum::<f32>() / s.len() as f32;
    (mean, s[s.len() / 2], s[(s.len() * 9 / 10).min(s.len() - 1)])
}

/// What a stutter is made of: the 99th and 99.9th percentiles of `v`, its worst, and how many
/// took more than twice its median.
fn hitches(v: &[f32]) -> (f32, f32, f32, usize) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0, 0);
    }
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    let at = |q: f32| s[((s.len() as f32 * q) as usize).min(s.len() - 1)];
    let median = s[s.len() / 2];
    let over = v.iter().filter(|&&x| x > median * 2.0).count();
    (at(0.99), at(0.999), s[s.len() - 1], over)
}

/// The `n` slowest of `v` (more than half again its median), slowest first: their indices.
fn worst(v: &[f32], n: usize) -> Vec<usize> {
    let (_, median, _) = stat(v);
    let mut idx: Vec<usize> = (0..v.len()).filter(|&i| v[i] > median * 1.5).collect();
    idx.sort_by(|&a, &b| v[b].total_cmp(&v[a]));
    idx.truncate(n);
    idx
}

/// How unevenly a thing moves from frame to frame, from where it was each frame: each frame's
/// step against the mean of the steps either side (0: even). The mean and 99th percentile of
/// that, and the frames it stood still or jumped (a step under a quarter, or over 1.75 times,
/// of its neighbours'), among those it moved in (over a centimetre a frame).
fn judder(at: &[glam::Vec3]) -> Option<(f32, f32, usize, usize, usize)> {
    let steps: Vec<f32> = at.windows(2).map(|w| w[1].distance(w[0])).collect();
    let mut off = Vec::new();
    let (mut stalls, mut jumps) = (0, 0);
    for w in steps.windows(3) {
        let around = (w[0] + w[2]) * 0.5;
        if around < 1e-2 {
            continue;
        }
        let r = w[1] / around;
        off.push((r - 1.0).abs());
        if r < 0.25 {
            stalls += 1;
        } else if r > 1.75 {
            jumps += 1;
        }
    }
    if off.is_empty() {
        return None;
    }
    let n = off.len();
    let mean = off.iter().sum::<f32>() / n as f32;
    off.sort_by(f32::total_cmp);
    Some((mean, off[(n * 99 / 100).min(n - 1)], stalls, jumps, n))
}

/// `stats` over `n` frames, a frame's worth.
fn per_frame(p: &PassStats, n: u32) -> [f64; 7] {
    let n = f64::from(n.max(1));
    [
        f64::from(p.draws) / n,
        f64::from(p.calls) / n,
        f64::from(p.instances) / n,
        p.triangles as f64 / n,
        f64::from(p.pipelines) / n,
        f64::from(p.bind_groups) / n,
        f64::from(p.buffers) / n,
    ]
}

fn pass_line(name: &str, p: &PassStats, n: u32) -> String {
    let [draws, calls, instances, tris, pipelines, groups, buffers] = per_frame(p, n);
    format!(
        "  {name:<8} {draws:8.0} draws ({calls:.0} calls) {instances:8.0} instances \
         {:9.0}k triangles  sets: {pipelines:.0} pipelines, {groups:.0} bind groups, \
         {buffers:.0} buffers",
        tris / 1000.0
    )
}

fn pass_json(p: &PassStats, n: u32) -> String {
    let [draws, calls, instances, tris, pipelines, groups, buffers] = per_frame(p, n);
    format!(
        "{{\"draws\": {draws:.1}, \"calls\": {calls:.1}, \"instances\": {instances:.1}, \
         \"triangles\": {tris:.0}, \"pipelines\": {pipelines:.1}, \"bind_groups\": {groups:.1}, \
         \"buffers\": {buffers:.1}}}"
    )
}

#[allow(clippy::too_many_lines)]
fn bench(s: &mut Session, args: &Args) -> Result<i32, String> {
    let mut scene = edited_scene(s, args)?;
    let fps_step = args.number("fps", 60.0)?.clamp(1.0, 1000.0);
    let dt = 1.0 / fps_step;
    // Where each tracked entity is each measured frame (as drawn).
    let tracked: Vec<String> = args.all("track").to_vec();
    let mut paths: Vec<Vec<glam::Vec3>> = vec![Vec::new(); tracked.len()];
    let count = args.number("frames", 600.0)?.max(1.0) as u32;
    let warmup = args.number("warmup", 2.0)?.max(0.0);
    let warm_frames = (warmup / dt).round() as u32;
    let size = args.sizes([1920, 1080])?[0];
    let serial = args.flag("serial");
    let quiet = args.flag("quiet");
    let path = args.get("camera").map(parse_path).transpose()?;
    let camera = screen_camera(&scene);
    if path.is_some() && camera.is_none() {
        return Err("--camera: the scene has no camera drawing to the screen".to_owned());
    }
    let events = match args.get("input") {
        Some(spec) => parse_input(spec)?,
        None => Vec::new(),
    };

    let (device, queue, gpu) = device()?;
    if !quiet {
        println!("{gpu}");
    }
    let graphics = s.graphics();
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, size);
    let mut state = FrameState::at(0.0);
    state.set_static_batching(true);
    let mut rt = start(s, &scene)?;
    let screen = [size[0] as f32, size[1] as f32];
    let mut down = HashSet::new();
    let mut failed = 0;
    let mut spline_meshes = umbara_runtime::splines::SplineMeshes::default();
    let mut in_flight = std::collections::VecDeque::new();
    let mut times = Times::default();
    let mut passes: Vec<(&'static str, Vec<f32>)> = Vec::new();
    let mut gpu_frames: Vec<f32> = Vec::new();
    // Each measured frame's GPU time and named scopes, for the slowest ones.
    let mut gpu_each: Vec<Option<f32>> = Vec::new();
    let mut scoped: Vec<Option<umbara_assets::profile::Frame>> = Vec::new();
    let mut draws = DrawStats::default();
    let mut recorded = Vec::new();
    let mut began = Instant::now();
    for f in 0..warm_frames + count {
        let measured = f >= warm_frames;
        if f == warm_frames {
            umbara_assets::profile::set_recording(true);
            let _ = umbara_assets::profile::end_frame();
            began = Instant::now();
        }
        let t0 = Instant::now();
        let t = f as f32 * dt;
        let input = input_at(&events, t, dt, &down, screen);
        down.clone_from(&input.down);
        {
            let _s = umbara_assets::profile::scope("Game: Update");
            spline_meshes.update(&scene, &s.db, &mut s.cache);
            umbara_runtime::terrain::ensure(&scene, &s.db);
            provide(s, &mut rt, &scene);
            rt.update(&mut scene, dt, &input);
        }
        let _ = rt.take_audio_commands();
        let _ = rt.take_scene_requests();
        failed += print_logs(&mut rt, t + dt, quiet);
        if let (Some(keys), Some(cam)) = (&path, camera) {
            let tp = (f as f32 - warm_frames as f32 + 1.0).max(0.0) * dt;
            let (eye, at) = path_at(keys, tp);
            place_camera(&mut scene, cam, eye, at);
        }
        let t1 = Instant::now();
        if measured {
            for (name, path) in tracked.iter().zip(&mut paths) {
                if let Some(e) = scene.find(name) {
                    path.push(scene.global_matrix(e).w_axis.truncate());
                }
            }
        }
        let cams = frame::cameras(
            &scene,
            &s.db,
            &mut s.cache,
            &mut state,
            &graphics,
            FrameInput { size, dt },
            &|_| false,
        );
        let t2 = Instant::now();
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        drop(cams);
        let t3 = Instant::now();
        {
            let _s = umbara_assets::profile::scope("Wait GPU");
            if serial {
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            } else {
                // As the player runs: two frames in flight, waiting for the one before last.
                in_flight.push_back(queue.submit([]));
                while in_flight.len() > 2 {
                    let idx = in_flight.pop_front();
                    let _ = device.poll(wgpu::PollType::Wait {
                        submission_index: idx,
                        timeout: Some(std::time::Duration::from_secs(5)),
                    });
                }
            }
        }
        let t4 = Instant::now();
        if !measured {
            continue;
        }
        let ms = |a: Instant, b: Instant| (b - a).as_secs_f32() * 1000.0;
        times.update.push(ms(t0, t1));
        times.build.push(ms(t1, t2));
        times.draw.push(ms(t2, t3));
        times.wait.push(ms(t3, t4));
        times.frame.push(ms(t0, t4));
        draws.add(&target.draw_stats());
        gpu_each.push(target.gpu_ms());
        if let Some(ms) = target.gpu_ms() {
            gpu_frames.push(ms);
            for &(name, ms) in target.gpu_passes() {
                match passes.iter_mut().find(|p| p.0 == name) {
                    Some(p) => p.1.push(ms),
                    None => passes.push((name, vec![ms])),
                }
            }
        }
        let fr = umbara_assets::profile::end_frame();
        if let Some(fr) = &fr {
            recorded.push(fr.clone());
        }
        scoped.push(fr);
    }
    let secs = began.elapsed().as_secs_f32();
    umbara_assets::profile::set_recording(false);

    let fps = count as f32 / secs.max(1e-6);
    let (_, frame_med, frame_p90) = stat(&times.frame);
    println!(
        "{count} frames at {}x{}: {fps:.1} fps (frame median {frame_med:.2} ms, p90 {frame_p90:.2} ms)",
        size[0], size[1]
    );
    // Stutter: the frames far slower than the rest, and where their time went.
    let (p99, p999, max, over) = hitches(&times.frame);
    println!(
        "Hitches: p99 {p99:.2} ms, p99.9 {p999:.2} ms, worst {max:.2} ms; {over} frames over twice the median"
    );
    for i in worst(&times.frame, 5) {
        let gpu = gpu_each
            .get(i)
            .copied()
            .flatten()
            .map_or_else(String::new, |g| format!(", GPU {g:.2}"));
        println!(
            "  frame {i} ({:.2} s): {:.2} ms = update {:.2}, build {:.2}, draw {:.2}, wait {:.2}{gpu}",
            (warm_frames as usize + i) as f32 * dt,
            times.frame[i],
            times.update[i],
            times.build[i],
            times.draw[i],
            times.wait[i],
        );
        if let Some(Some(fr)) = scoped.get(i) {
            for sc in fr.scopes.iter().filter(|sc| sc.depth <= 2 && sc.ms >= 1.0) {
                println!(
                    "    {:indent$}{:.2} ms  {}",
                    "",
                    sc.ms,
                    sc.name,
                    indent = usize::from(sc.depth) * 2
                );
            }
        }
    }
    // Motion: how evenly what's tracked moves, and each against the first (what the screen
    // shows of it, when the first is the camera).
    let mut lines: Vec<(String, Vec<glam::Vec3>)> =
        tracked.iter().cloned().zip(paths.iter().cloned()).collect();
    if paths.len() > 1 {
        for (name, path) in tracked.iter().zip(&paths).skip(1) {
            let rel = path.iter().zip(&paths[0]).map(|(a, b)| *a - *b).collect();
            lines.push((format!("{name} - {}", tracked[0]), rel));
        }
    }
    for (name, path) in &lines {
        match judder(path) {
            Some((mean, p99, stalls, jumps, n)) => println!(
                "Motion of {name}: uneven by {:.1} % on average (p99 {:.1} %), {stalls} stalls and {jumps} jumps in {n} frames",
                mean * 100.0,
                p99 * 100.0
            ),
            None => println!("Motion of {name}: not moving (or not in the scene)"),
        }
    }
    println!("CPU (mean / median / p90 ms):");
    for (name, v) in [
        ("update", &times.update),
        ("build", &times.build),
        ("draw", &times.draw),
        ("wait", &times.wait),
    ] {
        let (mean, med, p90) = stat(v);
        println!("  {name:<8} {mean:7.3} {med:7.3} {p90:7.3}");
    }
    let (gpu_mean, gpu_med, _) = stat(&gpu_frames);
    if gpu_frames.is_empty() {
        println!("GPU: this GPU takes no timestamps");
    } else {
        println!("GPU frame {gpu_mean:.3} ms (median {gpu_med:.3})");
        for (name, v) in &passes {
            let (mean, med, _) = stat(v);
            println!("  {mean:7.3} ms (median {med:7.3})  {name}");
        }
    }
    let n = count;
    println!(
        "Drawn a frame ({:.1} views, {:.1} pipeline-material groups, {:.1} occluded, \
         {:.1} object records written, {:.0} of {:.0} meshlets culled, {:.0} of {:.0} in shadows):",
        f64::from(draws.views) / f64::from(n),
        f64::from(draws.material_groups) / f64::from(n),
        f64::from(draws.occluded) / f64::from(n),
        f64::from(draws.objects_written) / f64::from(n),
        f64::from(draws.meshlets_culled) / f64::from(n),
        f64::from(draws.meshlets) / f64::from(n),
        f64::from(draws.shadow_meshlets_culled) / f64::from(n),
        f64::from(draws.shadow_meshlets) / f64::from(n),
    );
    println!("{}", pass_line("main", &draws.main, n));
    println!("{}", pass_line("shadows", &draws.shadows, n));
    if args.flag("profile") {
        print!(
            "{}",
            umbara_assets::profile::summary(&recorded, "Other (outside the scopes)")
        );
    }
    if let Some(file) = args.get("json") {
        let part = |v: &[f32]| {
            let (mean, med, p90) = stat(v);
            format!("{{\"mean\": {mean:.4}, \"median\": {med:.4}, \"p90\": {p90:.4}}}")
        };
        let gpu_passes: Vec<String> = passes
            .iter()
            .map(|(name, v)| format!("{:?}: {:.4}", name, stat(v).0))
            .collect();
        let json = format!(
            "{{\n  \"frames\": {count},\n  \"size\": [{}, {}],\n  \"fps\": {fps:.2},\n  \
             \"hitches\": {{\"p99\": {p99:.4}, \"p999\": {p999:.4}, \"max\": {max:.4}, \"over_twice_median\": {over}}},\n  \
             \"cpu\": {{\"update\": {}, \"build\": {}, \"draw\": {}, \"wait\": {}, \"frame\": {}}},\n  \
             \"gpu\": {{\"frame\": {gpu_mean:.4}, \"passes\": {{{}}}}},\n  \
             \"draws\": {{\"views\": {:.2}, \"material_groups\": {:.2}, \"occluded\": {:.2}, \"objects_written\": {:.2}, \
             \"meshlets\": {:.2}, \"meshlets_culled\": {:.2}, \"shadow_meshlets\": {:.2}, \"shadow_meshlets_culled\": {:.2}, \"main\": {}, \"shadows\": {}}}\n}}\n",
            size[0],
            size[1],
            part(&times.update),
            part(&times.build),
            part(&times.draw),
            part(&times.wait),
            part(&times.frame),
            gpu_passes.join(", "),
            f64::from(draws.views) / f64::from(n),
            f64::from(draws.material_groups) / f64::from(n),
            f64::from(draws.occluded) / f64::from(n),
            f64::from(draws.objects_written) / f64::from(n),
            f64::from(draws.meshlets) / f64::from(n),
            f64::from(draws.meshlets_culled) / f64::from(n),
            f64::from(draws.shadow_meshlets) / f64::from(n),
            f64::from(draws.shadow_meshlets_culled) / f64::from(n),
            pass_json(&draws.main, n),
            pass_json(&draws.shadows, n),
        );
        std::fs::write(file, json).map_err(|e| format!("{file}: {e}"))?;
    }
    Ok(i32::from(failed > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_are_mean_median_and_p90() {
        let v: Vec<f32> = (1..=10).map(|i| i as f32).collect();
        let (mean, med, p90) = stat(&v);
        assert!((mean - 5.5).abs() < 1e-6);
        assert_eq!(med, 6.0);
        assert_eq!(p90, 10.0);
        assert_eq!(stat(&[]), (0.0, 0.0, 0.0));
    }

    /// A stutter shows in the high percentiles, the worst frame and the count over twice the
    /// median; the slowest frames are found, slowest first.
    /// Even steps are no judder; a pose repeated every other frame (a fixed step drawn twice)
    /// is stalls and jumps.
    #[test]
    fn judder_tells_even_from_stepped_motion() {
        let even: Vec<glam::Vec3> = (0..100).map(|i| glam::Vec3::X * i as f32 * 0.1).collect();
        let Some((mean, _, stalls, jumps, _)) = judder(&even) else {
            unreachable!()
        };
        assert!(mean < 1e-3 && stalls == 0 && jumps == 0);
        let stepped: Vec<glam::Vec3> = (0..100).map(|i| glam::Vec3::X * (i / 2) as f32).collect();
        let Some((mean, _, stalls, jumps, _)) = judder(&stepped) else {
            unreachable!()
        };
        assert!(mean > 0.5 && stalls > 10, "{mean} {stalls} {jumps}");
        // Steps of 0.5 and 1.5 by turns: the long ones jump.
        let mut x = 0.0;
        let uneven: Vec<glam::Vec3> = (0..100)
            .map(|i| {
                x += if i % 2 == 0 { 0.5 } else { 1.5 };
                glam::Vec3::X * x
            })
            .collect();
        let Some((_, _, _, jumps, _)) = judder(&uneven) else {
            unreachable!()
        };
        assert!(jumps > 10, "{jumps}");
        assert!(judder(&[glam::Vec3::ZERO; 10]).is_none());
    }

    #[test]
    fn hitches_are_found() {
        let mut v = vec![10.0f32; 1000];
        v[100] = 50.0;
        v[700] = 30.0;
        let (_, p999, max, over) = hitches(&v);
        assert_eq!((max, over), (50.0, 2));
        assert!(p999 >= 30.0, "{p999}");
        assert_eq!(worst(&v, 5), vec![100, 700]);
        assert_eq!(hitches(&[]), (0.0, 0.0, 0.0, 0));
    }

    #[test]
    fn pass_counts_are_per_frame() {
        let p = PassStats {
            draws: 20,
            calls: 10,
            instances: 40,
            triangles: 4000,
            pipelines: 6,
            bind_groups: 8,
            buffers: 12,
        };
        assert_eq!(per_frame(&p, 2), [10.0, 5.0, 20.0, 2000.0, 3.0, 4.0, 6.0]);
        assert!(pass_json(&p, 2).contains("\"draws\": 10.0"));
    }
}
