//! Playing the rendering demos on two Engine pairs and comparing them
//! (`rusty-gpu-lane demos`, docs/demos.md). `fixtures/demos.json` gives each
//! demo its plays: the commands that start one, and the moments whose
//! pictures are compared. A play runs on held time, so every run shows the
//! same steps. Each frame is an output frame asked for, so how long the update
//! and the frame took is known for every one of them, and a capture keeps each
//! moment.

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    capture::{dotnet_root, hold_time, stage, wait_for_origin, Pair, STOP_TIMEOUT},
    lane::{
        judge, median, pass_medians, review_prompt, unix_seconds, Judged, LaneSettings, Memory,
        RenderReadout, RenderRun, RunReport, SceneResult, TimingDelta, Verdict,
    },
    Image,
};

/// The demos, relative to the Engine checkout.
pub const DEMOS_FILE: &str = "fixtures/demos.json";
/// Every play starts on a multiple of this many steps, so what follows the
/// world's time (wind, clouds) stands the same in each: a product serves well
/// within the first.
const START_STEPS: u64 = 600;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

pub const SLOWEST_FRAME: &str = "slowest frame";
pub const UPDATE: &str = "update";
pub const SLOWEST_UPDATE: &str = "slowest update";
/// The medians of the passes that run inside no other, together.
pub const GPU: &str = "gpu";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Demo {
    pub name: String,
    pub shows: String,
    /// The product's project, relative to the checkout.
    pub project: String,
    #[serde(default)]
    pub plays: Vec<Play>,
}

/// One run through a demo, the same every time.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Play {
    pub name: String,
    /// The live-debug commands that start it.
    pub setup: Vec<String>,
    /// World milliseconds from one frame to the next.
    #[serde(default = "default_frame_ms")]
    pub frame_ms: f64,
    /// Seconds after the setup whose frames are drawn and not timed: what
    /// streams in or bakes first.
    #[serde(default)]
    pub settle: f64,
    /// In order.
    #[serde(default)]
    pub cues: Vec<Cue>,
    /// Seconds after the setup, in order. Each picture is compared, with the
    /// frames since the one before. The last ends the play.
    pub moments: Vec<Moment>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Moment {
    pub name: String,
    pub at: f64,
}

/// Live-debug commands said some seconds into a play: another view, a storm,
/// a flight stopped so that its ground is all there for the picture.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cue {
    pub at: f64,
    pub say: Vec<String>,
}

fn default_frame_ms() -> f64 {
    100.0
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DemoFile {
    demos: Vec<Demo>,
}

pub fn read(checkout: &Path) -> Result<Vec<Demo>, String> {
    let path = checkout.join(DEMOS_FILE);
    let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str::<DemoFile>(&text)
        .map(|file| file.demos)
        .map_err(|error| format!("{}: {error}", path.display()))
}

pub struct DemosRequest<'a> {
    pub checkout: &'a Path,
    pub machine: &'a str,
    pub baseline: &'a Pair,
    pub candidate: &'a Pair,
    pub out: &'a Path,
    /// Staged products and logs.
    pub work: &'a Path,
    /// Only these demos, or `demo/play`, when not empty.
    pub only: &'a [String],
    pub repeats: u32,
}

/// Plays every selected demo with both pairs and judges each moment.
pub fn run(request: &DemosRequest<'_>) -> Result<RunReport, String> {
    let demos = read(request.checkout)?;
    let named = |demo: &Demo, play: &Play, only: &str| {
        only == demo.name || only == format!("{}/{}", demo.name, play.name)
    };
    let selected = |demo: &Demo, play: &Play| {
        request.only.is_empty() || request.only.iter().any(|only| named(demo, play, only))
    };
    let unmatched: Vec<String> = request
        .only
        .iter()
        .filter(|only| {
            !demos
                .iter()
                .any(|demo| demo.plays.iter().any(|play| named(demo, play, only)))
        })
        .cloned()
        .collect();
    let settings = LaneSettings {
        repeats: request.repeats.max(1),
        // Wall time over the host's socket, not a GPU median.
        frame_ratio_flag: 1.25,
        frame_delta_flag_ms: 1.0,
        ..LaneSettings::default()
    };
    let mut report = RunReport {
        machine: request.machine.to_owned(),
        adapter: String::new(),
        software_adapter: false,
        unmatched,
        baseline_source: format!("pair {}", request.baseline.version),
        candidate_source: format!("pair {}", request.candidate.version),
        checkout: Some(request.checkout.display().to_string()),
        started_at: unix_seconds(),
        fitted: Default::default(),
        verdict: Verdict::Pass,
        scenes: Vec::new(),
    };
    for demo in &demos {
        let plays: Vec<&Play> = demo
            .plays
            .iter()
            .filter(|play| selected(demo, play))
            .collect();
        if plays.is_empty() {
            continue;
        }
        let pairs = [request.baseline, request.candidate];
        let staged = pairs.map(|pair| stage_demo(request, demo, pair));
        for play in plays {
            eprintln!("rusty-gpu-lane: playing {}/{}", demo.name, play.name);
            let results = compare_play(request, demo, play, &staged, &settings, &mut report)?;
            report.scenes.extend(results);
        }
    }
    report.verdict = if report.scenes.is_empty() || !report.unmatched.is_empty() {
        Verdict::Failed
    } else {
        report
            .scenes
            .iter()
            .map(|scene| scene.verdict)
            .max()
            .unwrap_or(Verdict::Failed)
    };
    write(&report, request.out)?;
    Ok(report)
}

/// A demo staged on one pair.
struct Staged {
    pair: Pair,
    product: PathBuf,
    /// Why it is not the checkout's demo, when it is not.
    older: Option<String>,
}

/// Stages the checkout's demo, so both pairs show the same one. A pair built
/// before an API the demo uses gets the demo as it stood at the pair's commit.
fn stage_demo(request: &DemosRequest<'_>, demo: &Demo, pair: &Pair) -> Result<Staged, String> {
    let work = request.work.join(&pair.version);
    let staged = work.join(&demo.name);
    let _ = fs::remove_dir_all(&staged);
    fs::create_dir_all(&work).map_err(|error| format!("{}: {error}", work.display()))?;
    let stage_from = |root: &Path| {
        stage(
            pair,
            &root.join(&demo.project),
            &staged,
            &BTreeMap::new(),
            &work,
        )
    };
    let older = match stage_from(request.checkout) {
        Ok(()) => None,
        Err(error) => {
            let source = work.join("source");
            checkout_at(request.checkout, demo, pair, &source)
                .map_err(|older| format!("{error}; {older}"))?;
            stage_from(&source)?;
            Some(format!(
                "pair {} cannot build this checkout's demo and ran it as it stood at its own commit",
                pair.version
            ))
        }
    };
    Ok(Staged {
        pair: pair.clone(),
        product: staged,
        older,
    })
}

/// Writes the fixtures as they stood at the pair's commit under `to`: all of
/// them, as a demo may compile another's sources.
fn checkout_at(checkout: &Path, demo: &Demo, pair: &Pair, to: &Path) -> Result<(), String> {
    // 0.1.0-dev.<commit>, or 0.1.0-dev.lane<commit> from gpu-lane-pair.sh.
    let suffix = pair.version.rsplit('.').next().unwrap_or_default();
    let commit = suffix.trim_start_matches("lane");
    fs::create_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
    let output = Command::new("git")
        .current_dir(checkout)
        // Its own index leaves the checkout's alone.
        .env("GIT_INDEX_FILE", to.join("index"))
        .arg("--work-tree")
        .arg(to)
        .args(["checkout", "--force", commit, "--", "fixtures"])
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if !output.status.success() || !to.join(&demo.project).is_file() {
        return Err(format!(
            "the pair's own commit has no such demo {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn compare_play(
    request: &DemosRequest<'_>,
    demo: &Demo,
    play: &Play,
    staged: &[Result<Staged, String>; 2],
    settings: &LaneSettings,
    report: &mut RunReport,
) -> Result<Vec<SceneResult>, String> {
    let directory = request.out.join(&demo.name).join(&play.name);
    let mut played: [Vec<Played>; 2] = [Vec::new(), Vec::new()];
    let mut failed = [false, false];
    let mut reasons: Vec<String> = staged
        .iter()
        .flatten()
        .filter_map(|staged| staged.older.clone())
        .collect();
    let labels = ["baseline", "candidate"];
    for repeat in 0..settings.repeats {
        let order: [usize; 2] = if repeat % 2 == 0 { [0, 1] } else { [1, 0] };
        for which in order {
            if failed[which] {
                continue;
            }
            let label = format!("{}-{repeat}", labels[which]);
            let run = match &staged[which] {
                Ok(staged) => play_once(staged, play, &directory, &label, settings),
                Err(error) => Err(error.clone()),
            };
            match run {
                Ok(run) => {
                    let adapter = &run.readout.adapter;
                    if !report.adapter.split(" / ").any(|known| known == adapter) {
                        if !report.adapter.is_empty() {
                            report.adapter.push_str(" / ");
                        }
                        report.adapter.push_str(adapter);
                    }
                    report.software_adapter |= run.readout.software_adapter;
                    played[which].push(run);
                }
                Err(error) => {
                    failed[which] = true;
                    reasons.push(format!("{} failed: {error}", labels[which]));
                }
            }
        }
    }
    let mut results = Vec::new();
    // A side that did not play has nothing at any moment: say so once.
    let shown = if failed == [false, false] {
        play.moments.len()
    } else {
        1
    };
    for (index, moment) in play.moments.iter().take(shown).enumerate() {
        let slowest = [0, 1].map(|which| slowest_frame(&played[which], index));
        let runs = [0, 1].map(|which| runs_at(&played[which], index));
        let images = [0, 1].map(|which| {
            played[which]
                .iter()
                .map(|run| run.moments[index].image.clone())
                .collect::<Vec<_>>()
        });
        let notes = format!(
            "{}. The slowest frame drew {:.1} s in on the baseline and {:.1} s in on the candidate.",
            demo.shows, slowest[0].1, slowest[1].1
        );
        let place = directory.join(&moment.name);
        fs::create_dir_all(&place).map_err(|error| format!("{}: {error}", place.display()))?;
        let mut result = judge(
            Judged {
                name: &format!("{}/{}/{}", demo.name, play.name, moment.name),
                file: &demo.project,
                args: &play.setup,
                notes: &notes,
            },
            settings,
            &place,
            &runs,
            &images,
            failed,
            reasons.clone(),
        )?;
        if failed == [false, false] {
            let bakes = [0, 1].map(|which| {
                played[which]
                    .iter()
                    .map(|run| run.moments[index].bakes)
                    .collect::<Vec<_>>()
            });
            result.memory = Some([0, 1].map(|which| {
                let held = |of: fn(&Memory) -> Option<u64>| {
                    let mut each = played[which]
                        .iter()
                        .map(|run| of(&run.moments[index].memory))
                        .collect::<Option<Vec<_>>>()?;
                    each.sort_unstable();
                    each.get(each.len() / 2).copied()
                };
                Memory {
                    process_mib: held(|memory| memory.process_mib),
                    card_mib: held(|memory| memory.card_mib),
                }
            }));
            if let Some(more) = more_bakes(&bakes) {
                result.reasons.push(more);
                if result.verdict == Verdict::Pass {
                    result.verdict = Verdict::Flagged;
                }
            }
        }
        eprintln!("rusty-gpu-lane: {} {}", result.name, result.verdict.word());
        results.push(result);
    }
    Ok(results)
}

/// One frame: when in the play it drew, and how long the update to it and
/// its drawing took.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    seconds: f64,
    update_ms: f64,
    draw_ms: f64,
}

/// What a play gave at one moment.
#[derive(Debug, Clone, PartialEq)]
struct At {
    /// The timed frames since the moment before.
    frames: Vec<Frame>,
    passes: BTreeMap<String, f64>,
    gpu_ms: f64,
    /// Bakes of the indirect light volume since the moment before: they run
    /// on workers, so no pass or frame shows them.
    bakes: u64,
    memory: Memory,
    image: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
struct Played {
    readout: RenderReadout,
    moments: Vec<At>,
}

/// The frame that is slowest in every repeat's middle, and its second: a
/// stall that one repeat had is not it. Its index is the same in each.
fn slowest(played: &[Played], moment: usize, of: impl Fn(&Frame) -> f64) -> Option<usize> {
    let frames = played.first()?.moments[moment].frames.len();
    (0..frames)
        .map(|index| {
            let mut times: Vec<f64> = played
                .iter()
                .map(|run| of(&run.moments[moment].frames[index]))
                .collect();
            (index, median(&mut times))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn slowest_frame(played: &[Played], moment: usize) -> (usize, f64) {
    slowest(played, moment, |frame| frame.draw_ms).map_or((0, 0.0), |index| {
        (index, played[0].moments[moment].frames[index].seconds)
    })
}

/// Each repeat at one moment, as the lane judges a render.
fn runs_at(played: &[Played], moment: usize) -> Vec<RenderRun> {
    let draw = slowest(played, moment, |frame| frame.draw_ms);
    let update = slowest(played, moment, |frame| frame.update_ms);
    played
        .iter()
        .map(|run| {
            let at = &run.moments[moment];
            let middle =
                |of: fn(&Frame) -> f64| median(&mut at.frames.iter().map(of).collect::<Vec<_>>());
            let mut timings = BTreeMap::from([
                (UPDATE.to_owned(), middle(|f| f.update_ms)),
                (GPU.to_owned(), at.gpu_ms),
            ]);
            if let (Some(draw), Some(update)) = (draw, update) {
                timings.insert(SLOWEST_FRAME.to_owned(), at.frames[draw].draw_ms);
                timings.insert(SLOWEST_UPDATE.to_owned(), at.frames[update].update_ms);
            }
            RenderRun {
                readout: run.readout.clone(),
                frame_ms: middle(|f| f.draw_ms),
                timings,
                passes: at.passes.clone(),
            }
        })
        .collect()
}

/// Bakes start on wall time, so one more is chance: the candidate has to bake
/// at least two more in every repeat than the baseline did in any.
fn more_bakes(bakes: &[Vec<u64>; 2]) -> Option<String> {
    let most = bakes[0].iter().max()?;
    let fewest = bakes[1].iter().min()?;
    (*fewest >= most + 2).then(|| {
        format!(
            "the indirect light volume baked {fewest} times or more, where it baked {most} at most"
        )
    })
}

/// The host of one play, stopped when dropped.
struct Host {
    child: Child,
    authority: String,
}

impl Host {
    fn start(pair: &Pair, product: &Path, work: &Path) -> Result<Self, String> {
        let _ = fs::remove_dir_all(work);
        let persistence = work.join("persist");
        fs::create_dir_all(&persistence)
            .map_err(|error| format!("{}: {error}", persistence.display()))?;
        let program = pair.tool("rusty-product-host");
        let mut command = Command::new(&program);
        command
            .arg("--product")
            .arg(product)
            // Supervised, the host stops when its input closes, on every
            // system.
            .args(["--loader", "coreclr", "--supervised"])
            .arg("--persistence-root")
            .arg(&persistence)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(root) = dotnet_root() {
            command.env("DOTNET_ROOT", root);
        }
        let child = command
            .spawn()
            .map_err(|error| format!("{}: {error}", program.display()))?;
        let mut host = Self {
            child,
            authority: String::new(),
        };
        let origin = wait_for_origin(&mut host.child, &work.join("host.log"))?;
        host.authority = origin
            .strip_prefix("http://")
            .ok_or_else(|| format!("the host serves at {origin}"))?
            .trim_end_matches('/')
            .to_owned();
        Ok(host)
    }

    fn request(&self, method: &str, path: &str, body: &str) -> Result<(u16, Vec<u8>), String> {
        let failed = |error: std::io::Error| format!("{path}: {error}");
        let mut stream = TcpStream::connect(&self.authority).map_err(failed)?;
        stream
            .set_read_timeout(Some(ANSWER_TIMEOUT))
            .map_err(failed)?;
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
            self.authority,
            body.len()
        )
        .map_err(failed)?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response).map_err(failed)?;
        let end = response
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .ok_or_else(|| format!("{path}: a malformed answer"))?;
        let status = String::from_utf8_lossy(&response[..end])
            .split_whitespace()
            .nth(1)
            .and_then(|status| status.parse().ok())
            .ok_or_else(|| format!("{path}: an answer without a status"))?;
        response.drain(..end + 4);
        Ok((status, response))
    }

    fn say(&self, line: &str) -> Result<String, String> {
        let (status, body) =
            self.request("POST", "/__rusty/product/runtime/debug/execute", line)?;
        let text = String::from_utf8_lossy(&body).into_owned();
        if status != 200 {
            return Err(format!("`{line}` answered {status}: {}", text.trim()));
        }
        Ok(text)
    }

    fn say_json(&self, line: &str) -> Result<Value, String> {
        serde_json::from_str(&self.say(line)?).map_err(|error| format!("`{line}`: {error}"))
    }

    /// Holds time and brings the world to the step every play starts at.
    fn hold_at_start(&self) -> Result<(), String> {
        hold_time(
            |line| self.say(line),
            |step, _| Ok(step + START_STEPS - step % START_STEPS),
        )
    }

    fn advance(&self, milliseconds: f64) -> Result<(), String> {
        self.say(&format!("engine.time.advance {milliseconds}"))
            .map(|_| ())
    }

    /// Draws one output frame after frame `last` and answers its sequence.
    fn draw(&self, last: u64) -> Result<u64, String> {
        self.draw_by("engine.renderer.frame", last)
    }

    /// The same with nothing missing: what a play makes draws nothing until
    /// workers have made its shaders, which takes a slow machine longer than
    /// the play waits for it. A pair from before #12563 can't wait, and draws
    /// what it has.
    fn draw_settled(&self, last: u64) -> Result<u64, String> {
        match self.draw_by("engine.renderer.frame settled", last) {
            Err(error) if error.contains("usage:") => self.draw(last),
            drawn => drawn,
        }
    }

    /// The host waits two seconds for the frame, which the first can outlast.
    fn draw_by(&self, line: &str, last: u64) -> Result<u64, String> {
        let sequence = |answer: Value| answer["frame"]["sequence"].as_u64().unwrap_or(0);
        let late = match self.say_json(line) {
            Ok(answer) => return Ok(sequence(answer)),
            Err(error) if error.contains("in time") => error,
            Err(error) => return Err(error),
        };
        let started = Instant::now();
        while started.elapsed() < ANSWER_TIMEOUT {
            let shown = sequence(self.say_json("engine.renderer.drawing")?);
            if shown > last {
                return Ok(shown);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(late)
    }

    /// A lossless picture. It reads auto exposure and the fog's and clouds'
    /// histories, which only the output frames drawn before it move on.
    fn capture(&self, settings: &LaneSettings) -> Result<Image, String> {
        let path = format!(
            "/__rusty/product/runtime/frames/capture?format=rgba&width={}&height={}",
            settings.width, settings.height
        );
        let (status, body) = self.request("GET", &path, "")?;
        if status != 200 {
            return Err(format!(
                "the capture answered {status}: {}",
                String::from_utf8_lossy(&body).trim()
            ));
        }
        frame_image(&body)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let started = Instant::now();
        while started.elapsed() < STOP_TIMEOUT {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The picture in an `RSF1` answer with RGBA rows.
fn frame_image(bytes: &[u8]) -> Result<Image, String> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let (Some(header), Some(width), Some(height)) = (word(4), word(24), word(28)) else {
        return Err("the capture is cut short".to_owned());
    };
    let rgba = bytes.get(header as usize..).unwrap_or_default();
    if !bytes.starts_with(b"RSF1") || rgba.len() != width as usize * height as usize * 4 {
        return Err("the capture is not a whole RGBA frame".to_owned());
    }
    Ok(Image {
        width,
        height,
        rgba: rgba.to_vec(),
    })
}

fn play_once(
    staged: &Staged,
    play: &Play,
    directory: &Path,
    label: &str,
    settings: &LaneSettings,
) -> Result<Played, String> {
    let host = Host::start(
        &staged.pair,
        &staged.product,
        &directory.join(format!("{label}-host")),
    )?;
    host.hold_at_start()?;
    for line in &play.setup {
        host.say(line)?;
    }
    let milliseconds = |since: Instant| since.elapsed().as_secs_f64() * 1000.0;
    let mut moments = Vec::new();
    let mut frames = Vec::new();
    let mut count = 0u32;
    let mut drawn = host.draw_settled(0)?;
    let mut readout = None;
    let mut baked = 0;
    let mut cues = play.cues.iter().peekable();
    for moment in &play.moments {
        loop {
            let now = f64::from(count) * play.frame_ms / 1000.0;
            while let Some(cue) = cues.next_if(|cue| cue.at <= now) {
                for line in &cue.say {
                    host.say(line)?;
                }
            }
            count += 1;
            let seconds = f64::from(count) * play.frame_ms / 1000.0;
            let started = Instant::now();
            host.advance(play.frame_ms)?;
            let update_ms = milliseconds(started);
            let started = Instant::now();
            drawn = host.draw(drawn)?;
            let draw_ms = milliseconds(started);
            if seconds > play.settle {
                frames.push(Frame {
                    seconds,
                    update_ms,
                    draw_ms,
                });
            }
            if seconds >= moment.at {
                break;
            }
        }
        drawn = host.draw_settled(drawn)?;
        let image = host.capture(settings)?;
        let path = directory.join(format!("{label}-{}.png", moment.name));
        image.write_png(&path)?;
        let status = host.say_json("engine.renderer")?;
        let renderer = &status["renderer"];
        let passes = pass_medians(&renderer["gpu"]);
        let bakes = renderer["gpu"]["indirectLight"]["bakes"]
            .as_u64()
            .unwrap_or(0);
        moments.push(At {
            frames: std::mem::take(&mut frames),
            bakes: bakes - std::mem::replace(&mut baked, bakes),
            gpu_ms: outer_total(&renderer["gpu"], &passes),
            passes,
            memory: memory_of(host.child.id()),
            image: path,
        });
        readout = Some(readout_of(renderer));
    }
    Ok(Played {
        readout: readout.ok_or("the play names no moment")?,
        moments,
    })
}

/// What a program and those it started hold: resident memory and, where the
/// driver tells, graphics memory. Read from `/proc`, so on Linux only.
fn memory_of(program: u32) -> Memory {
    let number = |text: &str, key: &str| -> Option<u64> {
        let line = text.lines().find_map(|line| line.strip_prefix(key))?;
        line.split_whitespace().next()?.parse().ok()
    };
    let (mut process, mut clients) = (None, BTreeMap::new());
    let mut programs = vec![program];
    while let Some(id) = programs.pop() {
        let root = PathBuf::from(format!("/proc/{id}"));
        let read = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
        // Any of its threads may have started another.
        for thread in fs::read_dir(root.join("task"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let started = read(thread.path().join("children"));
            programs.extend(
                started
                    .split_whitespace()
                    .filter_map(|id| id.parse::<u32>().ok()),
            );
        }
        if let Some(kib) = number(&read(root.join("status")), "VmRSS:") {
            process = Some(process.unwrap_or(0) + kib);
        }
        // Several descriptors can be one client of the driver.
        for open in fs::read_dir(root.join("fdinfo"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let text = read(open.path());
            if let (Some(client), Some(kib)) = (
                number(&text, "drm-client-id:"),
                number(&text, "drm-total-vram:"),
            ) {
                clients.insert(client, kib);
            }
        }
    }
    Memory {
        process_mib: process.map(|kib| kib / 1024),
        card_mib: (!clients.is_empty()).then(|| clients.values().sum::<u64>() / 1024),
    }
}

/// The passes that run inside no other, summed: the frame's GPU time once.
fn outer_total(gpu: &Value, passes: &BTreeMap<String, f64>) -> f64 {
    gpu["passes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pass| pass["within"].is_null())
        .filter_map(|pass| passes.get(pass["pass"].as_str()?))
        .sum()
}

fn readout_of(renderer: &Value) -> RenderReadout {
    let adapter = renderer["adapter"].as_str().unwrap_or("unknown").to_owned();
    RenderReadout {
        software_adapter: adapter.ends_with("(software)") || adapter.contains("llvmpipe"),
        adapter,
        product: None,
        settings: renderer.get("settings").cloned(),
        upscale: None,
    }
}

fn write(report: &RunReport, out: &Path) -> Result<(), String> {
    let put = |name: &str, text: String| {
        let path = out.join(name);
        fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))
    };
    fs::create_dir_all(out).map_err(|error| format!("{}: {error}", out.display()))?;
    put(
        "report.json",
        serde_json::to_string_pretty(report).map_err(|error| error.to_string())?,
    )?;
    put("report.md", markdown(report))?;
    let flagged: Vec<&SceneResult> = report
        .scenes
        .iter()
        .filter(|scene| scene.verdict != Verdict::Pass)
        .collect();
    if !flagged.is_empty() {
        put("review-prompt.md", review_prompt(report, &flagged))?;
    }
    Ok(())
}

/// What got slower and what looks different, then every moment's times.
pub fn markdown(report: &RunReport) -> String {
    let mut text = format!(
        "Demos on **{}** ({}{}): **{}**\n\nBaseline `{}`, candidate `{}`.\n\n",
        report.machine,
        report.adapter,
        if report.software_adapter {
            ", software adapter: not GPU evidence"
        } else {
            ""
        },
        report.verdict.word(),
        report.baseline_source,
        report.candidate_source
    );
    if !report.unmatched.is_empty() {
        text.push_str(&format!(
            "**No such play:** {}.\n\n",
            report.unmatched.join(", ")
        ));
    }
    let flagged: Vec<&SceneResult> = report
        .scenes
        .iter()
        .filter(|scene| scene.verdict != Verdict::Pass)
        .collect();
    text.push_str("## Slower or different\n\n");
    if flagged.is_empty() {
        text.push_str("Nothing.\n");
    }
    for scene in flagged {
        text.push_str(&format!(
            "- **{}**: {}\n",
            scene.name,
            scene.reasons.join("; ")
        ));
    }
    text.push_str(
        "\n## Every moment\n\nMilliseconds, baseline → candidate. Frame and update are wall time over the host's socket, medians since the moment before; GPU is its passes' medians together, over the last 120 frames. Memory is what the program holds at the moment and card memory its part of the graphics card's, in MiB; nothing judges them.\n\n\
         | Moment | Changed | Frame | Slowest frame | Update | Slowest update | GPU | Memory | Card memory |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
    );
    for scene in &report.scenes {
        let delta = |delta: Option<&TimingDelta>| {
            delta.map_or("-".to_owned(), |delta| {
                format!("{:.2} → {:.2}", delta.baseline_ms, delta.candidate_ms)
            })
        };
        let held = |of: fn(&Memory) -> Option<u64>| {
            let both = scene
                .memory
                .as_ref()
                .map(|sides| [0, 1].map(|side| of(&sides[side])));
            match both {
                Some([Some(baseline), Some(candidate)]) => format!("{baseline} → {candidate}"),
                _ => "-".to_owned(),
            }
        };
        let timing = |name: &str| delta(scene.timings.iter().find(|delta| delta.name == name));
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            scene.name,
            scene.image.map_or("-".to_owned(), |diff| format!(
                "{:.3}%",
                diff.changed_share * 100.0
            )),
            delta(scene.frame.as_ref()),
            timing(SLOWEST_FRAME),
            timing(UPDATE),
            timing(SLOWEST_UPDATE),
            timing(GPU),
            held(|memory| memory.process_mib),
            held(|memory| memory.card_mib),
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::LONGEST_ADVANCE_MS;

    fn checkout() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
    }

    #[test]
    fn every_play_has_moments_in_order_after_it_settled() {
        let demos = read(&checkout()).unwrap();
        for demo in &demos {
            assert!(checkout().join(&demo.project).is_file(), "{}", demo.name);
            for play in &demo.plays {
                let name = format!("{}/{}", demo.name, play.name);
                let mut last = play.settle;
                for moment in &play.moments {
                    assert!(moment.at > last, "{name}/{}", moment.name);
                    last = moment.at;
                }
                assert!(!play.moments.is_empty(), "{name}");
                assert!(play.cues.iter().all(|cue| cue.at < last), "{name}");
                assert!(play.cues.is_sorted_by(|a, b| a.at <= b.at), "{name}");
                assert!(play.frame_ms <= LONGEST_ADVANCE_MS, "{name}");
            }
        }
    }

    fn played(draws: &[f64]) -> Played {
        let frames = draws
            .iter()
            .enumerate()
            .map(|(index, &draw_ms)| Frame {
                seconds: index as f64,
                update_ms: 1.0,
                draw_ms,
            })
            .collect();
        Played {
            readout: readout_of(&serde_json::json!({ "adapter": "a GPU" })),
            moments: vec![At {
                frames,
                passes: BTreeMap::new(),
                gpu_ms: 0.0,
                bakes: 0,
                memory: Memory::default(),
                image: PathBuf::new(),
            }],
        }
    }

    #[test]
    fn the_slowest_frame_is_slow_in_every_repeat() {
        // Each repeat stalls once somewhere; only the third frame is slow
        // each time.
        let runs = [
            played(&[90.0, 5.0, 20.0, 5.0]),
            played(&[5.0, 80.0, 21.0, 5.0]),
            played(&[5.0, 5.0, 22.0, 70.0]),
        ];
        assert_eq!(slowest_frame(&runs, 0), (2, 2.0));
        let slowest: Vec<f64> = runs_at(&runs, 0)
            .iter()
            .map(|run| run.timings[SLOWEST_FRAME])
            .collect();
        assert_eq!(slowest, [20.0, 21.0, 22.0]);
    }

    #[test]
    fn bakes_that_never_end_are_told_from_one_more() {
        assert_eq!(more_bakes(&[vec![0, 1], vec![1, 1]]), None);
        assert!(more_bakes(&[vec![0, 1], vec![4, 5]]).is_some());
    }

    #[test]
    fn a_pass_inside_another_counts_once() {
        let gpu = serde_json::json!({ "passes": [
            { "pass": "world", "timedFrames": 3, "medianGpuMs": 2.0 },
            { "pass": "water-copy", "timedFrames": 3, "medianGpuMs": 0.5, "within": "world" },
            { "pass": "shadows", "timedFrames": 3, "medianGpuMs": 1.0 },
            { "pass": "splats", "timedFrames": 0, "medianGpuMs": 0.0 }
        ]});
        let passes = pass_medians(&gpu);
        assert_eq!(passes.len(), 3);
        assert_eq!(outer_total(&gpu, &passes), 3.0);
    }

    #[test]
    fn a_capture_is_read_past_its_header() {
        let mut bytes = vec![0u8; 44];
        bytes[..4].copy_from_slice(b"RSF1");
        bytes[4] = 44;
        bytes[24] = 2;
        bytes[28] = 1;
        assert!(frame_image(&bytes).is_err(), "no rows");
        bytes.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        let image = frame_image(&bytes).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
