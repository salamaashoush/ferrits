//! Web Audio, held to the page's own.
//!
//! Node has no Web Audio, so the reference is Chrome: every fixture under
//! `tests/audio/` runs here under `--rc-check` and in a headless Chrome page
//! with Chrome's own implementation, and the two outputs are compared line
//! by line with the numbers in them compared to a tolerance, since a render
//! is floating point and the last bit is the FFT's. A fixture names its
//! tolerance on a `// tolerance:` line; without one it is a millionth.
//!
//! A fixture that names `ferrits:` or carries `// oracle: none` has no page
//! to compare with, a realtime context among them, and is held to its own
//! last line instead. A machine without Chrome skips the comparisons and
//! says so. One carrying `// ferrits-refuses:` is a program the page runs and
//! this compiler stops, and is held to stopping with that message.
//! `tests/types/` is where a refusal usually lives, and it cannot hold these:
//! every probe there is clean under node's types, which have no Web Audio.

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::idl;
use crate::oracle;
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

use super::canvas::{Standard, coverage};

pub const GROUP: &str = "audio";

const WEBAUDIO: Standard = Standard {
    path: "runtime/vendor/w3c/webaudio.idl",
    module: "ferrits:audio",
    owned: OWNED,
    renamed: &[] as &[idl::Renamed],
    scratch: "webaudio-idl",
    done: "webaudio idl: ok",
    realm: Some(&WORKLET),
    also: &[],
};

/// What a file an `addModule` reached sees on its global object, which a
/// program has nowhere else: the probe adds its checks as a module.
const WORKLET: idl::Realm<'static> = idl::Realm {
    blocks: &["AudioWorkletGlobalScope", "AudioWorkletProcessor", "AudioParamDescriptor"],
    scopes: &["AudioWorkletGlobalScope"],
    file: "scope.ts",
    enter: "import { OfflineAudioContext as ProbeContext } from \"ferrits:audio\";\n\
            await new ProbeContext(1, 128, 48000).audioWorklet.addModule(new URL(\"./scope.ts\", import.meta.url));",
};

/// The declarations of the pinned `webaudio.idl` the package answers for
/// whole. An interface joins the list when every member it declares is
/// built, and the list is what is left to do read the other way.
const OWNED: &[&str] = &[
    "AnalyserNode",
    "AnalyserOptions",
    "AudioBuffer",
    "AudioBufferOptions",
    "AudioBufferSourceNode",
    "AudioBufferSourceOptions",
    "AudioContext",
    "AudioContextLatencyCategory",
    "AudioContextOptions",
    "AudioContextRenderSizeCategory",
    "AudioContextState",
    "AudioDestinationNode",
    "AudioListener",
    "AudioNode",
    "AudioNodeOptions",
    "AudioParam",
    "AudioParamDescriptor",
    "AudioParamMap",
    "AudioPlaybackStats",
    "AudioProcessingEvent",
    "AudioProcessingEventInit",
    "AudioScheduledSourceNode",
    "AudioSinkInfo",
    "AudioSinkOptions",
    "AudioSinkType",
    "AudioTimestamp",
    "AudioWorklet",
    "AudioWorkletGlobalScope",
    "AudioWorkletNode",
    "AudioWorkletNodeOptions",
    "AudioWorkletProcessor",
    "AutomationRate",
    "BaseAudioContext",
    "BiquadFilterNode",
    "BiquadFilterOptions",
    "BiquadFilterType",
    "ChannelCountMode",
    "ChannelInterpretation",
    "ChannelMergerNode",
    "ChannelMergerOptions",
    "ChannelSplitterNode",
    "ChannelSplitterOptions",
    "ConstantSourceNode",
    "ConstantSourceOptions",
    "ConvolverNode",
    "ConvolverOptions",
    "DelayNode",
    "DelayOptions",
    "DistanceModelType",
    "DynamicsCompressorNode",
    "DynamicsCompressorOptions",
    "GainNode",
    "GainOptions",
    "IIRFilterNode",
    "IIRFilterOptions",
    "MediaElementAudioSourceNode",
    "MediaElementAudioSourceOptions",
    "MediaStreamAudioDestinationNode",
    "MediaStreamAudioSourceNode",
    "MediaStreamAudioSourceOptions",
    "MediaStreamTrackAudioSourceNode",
    "MediaStreamTrackAudioSourceOptions",
    "OfflineAudioCompletionEvent",
    "OfflineAudioCompletionEventInit",
    "OfflineAudioContext",
    "OfflineAudioContextOptions",
    "OscillatorNode",
    "OscillatorOptions",
    "OscillatorType",
    "OverSampleType",
    "PannerNode",
    "PannerOptions",
    "PanningModelType",
    "PeriodicWave",
    "PeriodicWaveConstraints",
    "PeriodicWaveOptions",
    "ScriptProcessorNode",
    "StereoPannerNode",
    "StereoPannerOptions",
    "WaveShaperNode",
    "WaveShaperOptions",
];

const CHROME: &str = "crates/gate/src/groups/audio/chrome.mjs";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = page_fixtures(ctx, GROUP, "tests/audio");
    out.push(Check::new(GROUP, "every member of the pinned Web Audio IDL", |ctx| {
        coverage(ctx, &WEBAUDIO)
    }));
    out
}

/// Every fixture under `dir`, each held to Chrome's page the way this
/// group's are. The `media` group's are the same checks over its own.
pub(crate) fn page_fixtures(ctx: &Ctx, group: &'static str, dir: &str) -> Vec<Check> {
    // A program with a worklet is a directory: `main.ts` and the module it adds.
    let mut files = ts_files(&ctx.root.join(dir));
    files.extend(main_files(&ctx.root.join(dir)));
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let own = text.contains("ferrits:") || text.contains("// oracle: none");
            // A fixture that draws on a canvas needs Dawn and the Skia shim,
            // which the canvas group skips without in the same words.
            let draws = text.contains("OffscreenCanvas") || text.contains("createImageBitmap");
            // A fixture decoding on the machine's own decoder says which
            // one, and a machine without it skips rather than fails.
            let hardware = text.lines().find_map(|l| l.trim().strip_prefix("// hardware:")).map(|h| h.trim().to_string());
            let tolerance = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("// tolerance:"))
                .and_then(|t| t.trim().parse::<f64>().ok())
                .unwrap_or(1e-6);
            let p = Program::load(&ctx.root, &path);
            Check::new(group, p.name.clone(), move |ctx| {
                if draws && !canvas_libraries() {
                    return Outcome::Skip("draws on a canvas: set FERRITS_DAWN_LIBRARY and FERRITS_SKIA_LIBRARY".into());
                }
                if hardware.as_deref() == Some("vaapi") && !vaapi() {
                    return Outcome::Skip("decodes through VA-API: no libva, or no render node".into());
                }
                if let Some(want) = p.header.ferrits_refuses.clone() {
                    refused(ctx, &p, &want)
                } else if own {
                    alone(ctx, &p)
                } else {
                    against_chrome(ctx, &p, tolerance)
                }
            })
        })
        .collect()
}

/// Whether the machine has what `runtime/vaapi.c` opens: libva where the
/// dynamic loader looks for it, and a DRM render node.
fn vaapi() -> bool {
    let lib = ["/usr/lib", "/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu"]
        .iter()
        .any(|d| std::path::Path::new(d).join("libva.so.2").exists());
    let node = std::fs::read_dir("/dev/dri")
        .map(|entries| entries.flatten().any(|e| e.file_name().to_string_lossy().starts_with("renderD")))
        .unwrap_or(false);
    lib && node
}

/// Whether the two libraries a canvas draws with are where the environment
/// says, which is what `canvas.rs` asks as well.
fn canvas_libraries() -> bool {
    ["FERRITS_DAWN_LIBRARY", "FERRITS_SKIA_LIBRARY"]
        .iter()
        .all(|name| std::env::var(name).is_ok_and(|p| std::path::Path::new(&p).is_file()))
}

fn ours(ctx: &Ctx, p: &Program) -> Result<String, Outcome> {
    let built = build::build(ctx, p, &["--rc-check"])
        .map_err(|e| Outcome::Fail(format!("compile: {}", build::head(&e, 2))))?;
    // What the program logs, which is what the page's harness captures: a
    // throw a worklet reports goes to Chrome's console and to standard error
    // here, and neither is in the comparison.
    let spec = RunSpec { timeout: ctx.timeout, split: true, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    let text = out.stdout_str();
    if !out.ok() {
        let told = format!("{text}{}", out.stderr_str());
        return Err(Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&told, 4))));
    }
    Ok(text)
}

fn refused(ctx: &Ctx, p: &Program, want: &str) -> Outcome {
    let got = build::check(ctx, p);
    let text = got.stdout_str();
    if got.ok() {
        return Outcome::Fail("declares a refusal that no longer fires".into());
    }
    if !text.contains(want) {
        return Outcome::Fail(format!("refused for a different reason than it declares\n{}", build::head(&text, 3)));
    }
    Outcome::Pass("refused by name".into())
}

fn alone(ctx: &Ctx, p: &Program) -> Outcome {
    match ours(ctx, p) {
        Ok(text) => {
            let last = text.lines().last().unwrap_or("").to_string();
            if last.ends_with(": ok") { Outcome::Pass(last) } else { Outcome::Fail(build::head(&text, 6)) }
        }
        Err(o) => o,
    }
}

fn against_chrome(ctx: &Ctx, p: &Program, tolerance: f64) -> Outcome {
    let mine = match ours(ctx, p) {
        Ok(text) => text,
        Err(o) => return o,
    };
    let Some(page) = oracle::chrome(ctx, p, &p.path, &ctx.root.join(CHROME)) else {
        return Outcome::Skip("no Chrome to hold the page to: `just chrome` fetches the Stable release".into());
    };
    let theirs = page.stdout_str();
    if theirs.trim().is_empty() {
        return Outcome::Fail(format!("Chrome printed nothing\n{}", build::head(&page.stderr_str(), 4)));
    }
    match compare(&mine, &theirs, tolerance) {
        Ok(worst) => Outcome::Pass(format!(
            "{} lines as Chrome, within {worst:.2e}",
            theirs.lines().count()
        )),
        Err(e) => Outcome::Fail(e),
    }
}

/// Line by line, and word by word within a line: equal words agree, and two
/// words that are both numbers agree within `tolerance` of the larger of one
/// and the page's value. The worst difference seen, or the first lines that
/// disagree.
fn compare(mine: &str, theirs: &str, tolerance: f64) -> Result<f64, String> {
    let a: Vec<&str> = mine.lines().collect();
    let b: Vec<&str> = theirs.lines().collect();
    let mut worst = 0f64;
    let mut bad = Vec::new();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or("<missing>");
        let y = b.get(i).copied().unwrap_or("<missing>");
        let wx: Vec<&str> = x.split_whitespace().collect();
        let wy: Vec<&str> = y.split_whitespace().collect();
        let mut same = wx.len() == wy.len();
        if same {
            for (p, q) in wx.iter().zip(&wy) {
                if p == q {
                    continue;
                }
                match (p.parse::<f64>(), q.parse::<f64>()) {
                    (Ok(u), Ok(v)) => {
                        let d = (u - v).abs();
                        worst = worst.max(d);
                        if d > tolerance * v.abs().max(1.0) {
                            same = false;
                        }
                    }
                    _ => same = false,
                }
            }
        }
        if !same && bad.len() < 3 {
            bad.push(format!("line {}:\n  here   {}\n  Chrome {}", i + 1, clip(x), clip(y)));
        }
    }
    if bad.is_empty() { Ok(worst) } else { Err(bad.join("\n")) }
}

fn clip(line: &str) -> String {
    if line.len() <= 160 { line.to_string() } else { format!("{}...", &line[..line.floor_char_boundary(160)]) }
}
