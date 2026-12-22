//! Headless DeckCraft. `deckcraft-cli help` explains each subcommand (`help.rs`).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

/// The desktop app's agent settings (Preferences › AI Integrations), shared: plain `mcp` reads the
/// closed-app choice and the agent folders the app saved.
#[cfg(not(target_arch = "wasm32"))]
#[path = "../../deckcraft/src/agent_settings.rs"]
mod agent_settings;
mod automation_args;
/// The desktop app's settings folder, shared: the open window publishes its agent connection there.
#[cfg(not(target_arch = "wasm32"))]
#[path = "../../deckcraft/src/platform_dir.rs"]
mod platform_dir;

mod help;

use std::io::Read;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(target_arch = "wasm32"))]
use craft::automation::args::{ControlOptions, EnvNames, FlagNames};
use deckcraft_engine::Session;
use serde_json::{Value, json};

static STDOUT_CLOSED: AtomicBool = AtomicBool::new(false);

macro_rules! outln {
    ($($arg:tt)*) => {{
        if !STDOUT_CLOSED.load(Ordering::Relaxed) && let Err(e) = stdout_line(format_args!($($arg)*)) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                STDOUT_CLOSED.store(true, Ordering::Relaxed);
            } else {
                eprintln!("deckcraft-cli: can't write to stdout: {e}");
                std::process::exit(1);
            }
        }
    }};
}

fn stdout_line(args: std::fmt::Arguments<'_>) -> std::io::Result<()> {
    use std::io::Write as _;
    #[cfg(unix)]
    let mut stdout = {
        use std::os::fd::AsFd as _;
        std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned()?)
    };
    #[cfg(not(unix))]
    let mut stdout = std::io::stdout();
    stdout.write_all(format!("{args}\n").as_bytes())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // nightly-v1 is a desktop-only launcher protocol. Never let GUI profile arguments fall through
    // to stable CLI/MCP directory discovery.
    if args
        .iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| arg == "--launch-profile" || arg == "--profile-root" || arg.starts_with("--launch-profile=") || arg.starts_with("--profile-root="))
    {
        eprintln!("nightly-v1 is supported only by the DeckCraft desktop launcher protocol");
        return ExitCode::from(2);
    }
    let rest = args.get(1..).unwrap_or(&[]);
    let asks_help = rest.iter().any(|a| a == "--help" || a == "-h");
    if let Some(page) = args.first().filter(|_| asks_help).and_then(|n| help::page(n)) {
        outln!("{page}");
        return ExitCode::SUCCESS;
    }
    craft::font_catalog::app::configure(craft::font_catalog::app::AppFonts {
        dirs: craft::font_catalog::office_font_dirs(&craft::font_catalog::FontEnv::from_process()),
        ..Default::default()
    });
    match args.first().map(String::as_str) {
        Some("help" | "--help" | "-h") => match rest.first() {
            None => {
                outln!("{}", help::overview());
                ExitCode::SUCCESS
            }
            Some(name) => match help::page(name) {
                Some(page) => {
                    outln!("{page}");
                    ExitCode::SUCCESS
                }
                None => unknown(name),
            },
        },
        Some("--version" | "-V" | "version") => {
            outln!("deckcraft-cli {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("info") => report(info(rest)),
        Some("bench") => report(bench(rest)),
        Some("render") => report(render(rest)),
        Some("render-transition") => report(render_transition(rest)),
        Some("convert") => report(convert(rest)),
        Some("run") => report(run(rest)),
        Some("camera-background") => report(camera_background(rest)),
        Some("commands") => {
            let f = rest.first().map(|x| x.to_lowercase());
            for c in deckcraft_engine::command_specs()
                .iter()
                .filter(|c| f.as_ref().is_none_or(|f| c.id.to_lowercase().contains(f.as_str()) || c.label.to_lowercase().contains(f.as_str())))
            {
                match c.params.strip_prefix("{}") {
                    Some(answer) => outln!("{} — {}{answer}", c.id, c.label),
                    None => outln!("{} — {}: {}", c.id, c.label, c.params),
                }
            }
            ExitCode::SUCCESS
        }
        Some("describe") => report(describe(rest.first().map(String::as_str))),
        Some("app") => report(app(rest)),
        Some("mcp") => report(mcp(rest)),
        Some("links") => {
            use deckcraft_engine::links::{APP_PAGE, DISCORD, GITHUB, WEBSITE};
            outln!("Discord   {DISCORD}\nWebsite   {WEBSITE}\nApp page  {APP_PAGE}\nGitHub    {GITHUB}");
            ExitCode::SUCCESS
        }
        Some(other) => unknown(other),
        None => usage(),
    }
}

fn is_help(arg: &str) -> bool {
    matches!(arg, "--help" | "-h")
}

/// The help page of subcommand `name`, else the overview.
fn help_page(name: &str) -> String {
    help::page(name).unwrap_or_else(help::overview)
}

fn unknown(sub: &str) -> ExitCode {
    eprintln!("deckcraft-cli: unknown subcommand `{sub}`\n");
    usage()
}

fn usage() -> ExitCode {
    eprintln!("{}", help::overview());
    eprintln!("\nCommunity: {}  ·  {}", deckcraft_engine::links::DISCORD, deckcraft_engine::links::APP_PAGE);
    ExitCode::FAILURE
}

fn report(r: Result<(), String>) -> ExitCode {
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("deckcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

fn open(s: &mut Session, input: Option<&str>, sample: bool) -> Result<(), String> {
    if sample {
        return deckcraft_engine::sample::open_sample(s).map_err(|e| e.to_string());
    }
    match input {
        Some(p) => {
            let opened = s.execute("file.open", &json!({"path": p})).map_err(|e| e.to_string())?;
            warn_if_damaged(p, &opened);
            Ok(())
        }
        None => s.execute("file.new", &json!({})).map(|_| ()).map_err(|e| e.to_string()),
    }
}

/// Say on stderr what a file lost on opening, so a saved copy doesn't silently miss it (#203).
fn warn_if_damaged(path: &str, opened: &serde_json::Value) {
    let count = |key: &str| opened.get(key).and_then(|v| v.as_array()).map_or(0, |a| a.len());
    let (slides, media) = (count("lostSlides"), count("damagedMedia"));
    if slides > 0 {
        eprintln!("deckcraft-cli: warning: {path}: {slides} slide{} couldn't be read and left out", if slides == 1 { "" } else { "s" });
    }
    for w in opened.get("importWarnings").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|w| w.as_str()) {
        eprintln!("deckcraft-cli: warning: {path}: {w}");
    }
    if media > 0 {
        eprintln!("deckcraft-cli: warning: {path}: {media} picture or media file{} couldn't be read", if media == 1 { "" } else { "s" });
    }
}

/// Median and slowest of `runs` timings of `f`, in milliseconds.
fn time_ms(runs: usize, mut f: impl FnMut() -> Result<(), String>) -> Result<(f64, f64), String> {
    let mut ms = Vec::with_capacity(runs);
    for _ in 0..runs.max(1) {
        let t = std::time::Instant::now();
        f()?;
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(summarize_ms(ms))
}

/// Summarize one population of measurements; each maximum must come from that population.
fn summarize_ms(mut ms: Vec<f64>) -> (f64, f64) {
    ms.sort_by(f64::total_cmp);
    (ms.get(ms.len() / 2).copied().unwrap_or(0.0), ms.last().copied().unwrap_or(0.0))
}

/// Peak resident memory of this process in MiB (Linux `VmHWM`); `None` elsewhere.
fn peak_rss_mib() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: f64 = s.lines().find_map(|l| l.strip_prefix("VmHWM:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb / 1024.0)
}

/// The performance baseline (docs/gaps.md "No baseline"): how long a deck takes to open, to
/// render each slide, to save and to export, and the peak memory, as JSON or a table.
fn bench(args: &[String]) -> Result<(), String> {
    use deckcraft_engine::cmd::file::{open_presentation, save_bytes};
    let mut input = None;
    let mut sample = false;
    let mut runs = 5usize;
    let mut as_json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sample" => sample = true,
            "--json" => as_json = true,
            "--runs" => {
                runs = it.next().and_then(|v| v.parse().ok()).filter(|n| (1..=1000).contains(n)).ok_or("--runs needs a number from 1 to 1000")?
            }
            f if !f.starts_with("--") && input.is_none() => input = Some(f.to_string()),
            o => return Err(format!("bench: unknown argument `{o}`")),
        }
    }
    if input.is_none() && !sample {
        return Err("bench needs a FILE or --sample".into());
    }
    let mut s = Session::new();
    let (name, bytes) = match &input {
        Some(p) => (p.clone(), std::fs::read(p).map_err(|e| format!("{p}: {e}"))?),
        None => {
            open(&mut s, None, true)?;
            let doc = &s.doc().map_err(|e| e.to_string())?.doc;
            ("sample.deckcraft".to_string(), save_bytes(doc, "deckcraft").map_err(|e| e.to_string())?)
        }
    };
    let e = |x: deckcraft_engine::EngineError| x.to_string();
    let doc = open_presentation(&name, &bytes).map_err(e)?;
    let slides = doc.slides.len();
    let open = time_ms(runs, || open_presentation(&name, &bytes).map(|_| ()).map_err(e))?;
    let opts = deckcraft_engine::render::RenderOpts { scale: 1.0, ..Default::default() };
    let mut per_slide = vec![];
    for i in 0..slides {
        per_slide.push(time_ms(runs, || {
            deckcraft_engine::render::render_slide(&doc, i, &opts);
            Ok(())
        })?);
    }
    let pptx = save_bytes(&doc, "pptx").map_err(e)?;
    let mut steps = vec![
        ("open", open),
        ("save .deckcraft", time_ms(runs, || save_bytes(&doc, "deckcraft").map(|_| ()).map_err(e))?),
        ("save .pptx", time_ms(runs, || save_bytes(&doc, "pptx").map(|_| ()).map_err(e))?),
        ("open .pptx", time_ms(runs, || open_presentation("bench.pptx", &pptx).map(|_| ()).map_err(e))?),
        ("export .pdf", time_ms(runs, || save_bytes(&doc, "pdf").map(|_| ()).map_err(e))?),
    ];
    let render_all = time_ms(runs, || {
        for i in 0..slides {
            deckcraft_engine::render::render_slide(&doc, i, &opts);
        }
        Ok(())
    })?;
    steps.insert(1, ("render all slides (1×)", render_all));
    let peak = peak_rss_mib();
    if as_json {
        let v = json!({
            "file": name,
            "bytes": bytes.len(),
            "slides": slides,
            "runs": runs,
            "steps": steps.iter().map(|(k, (m, x))| json!({"step": k, "medianMs": m, "maxMs": x})).collect::<Vec<_>>(),
            "renderMsPerSlide": per_slide.iter().map(|m| m.0).collect::<Vec<_>>(),
            "peakRssMiB": peak,
        });
        outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        outln!("{name}: {slides} slides, {} KiB, median of {runs} runs", bytes.len() / 1024);
        for (k, (m, x)) in &steps {
            outln!("  {k:<24} {m:>9.1} ms   (slowest {x:.1} ms)");
        }
        if let Some((i, m)) = per_slide.iter().enumerate().max_by(|a, b| a.1.0.total_cmp(&b.1.0)) {
            outln!("  slowest slide            {:>9.1} ms   (slide {})", m.0, i + 1);
        }
        if let Some(p) = peak {
            outln!("  peak memory              {p:>9.1} MiB");
        }
    }
    Ok(())
}

fn info(args: &[String]) -> Result<(), String> {
    if args.first().is_some_and(|a| is_help(a)) {
        outln!("{}", help_page("info"));
        return Ok(());
    }
    let path = args.first().ok_or("info needs a FILE")?;
    let mut s = Session::new();
    open(&mut s, Some(path), false)?;
    let v = s.execute("document.inspect", &json!({})).map_err(|e| e.to_string())?;
    outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    Ok(())
}

/// Parse a radius argument as a finite number: JSON turns `NaN`/`inf` into `null`, which would let
/// `radius_param` silently substitute its default instead of rejecting the argument.
fn radius_arg(value: Option<&String>, flag: &str) -> Result<f64, String> {
    let raw = value.ok_or_else(|| format!("{flag} needs a number"))?;
    let parsed = raw.parse::<f64>().map_err(|_| format!("{flag} needs a number"))?;
    if !parsed.is_finite() {
        return Err(format!("{flag} needs a finite number"));
    }
    Ok(parsed)
}

/// `camera-background`: the offscreen proof of the segmentation pipeline. It reads a PNG, runs the
/// installed model (or the model at `--model`), writes the composite as a PNG and prints the time.
fn camera_background(args: &[String]) -> Result<(), String> {
    let mut image = None;
    let mut mode = None;
    let mut background = None;
    let mut color = None;
    let mut out = None;
    let mut model = None;
    let mut feather = None;
    let mut blur = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--image" => image = Some(it.next().ok_or("--image needs a path")?.clone()),
            "--mode" => mode = Some(it.next().ok_or("--mode needs normal, removed, blur or custom")?.clone()),
            "--background" => background = Some(it.next().ok_or("--background needs a path")?.clone()),
            "--color" => color = Some(it.next().ok_or("--color needs r,g,b")?.clone()),
            "--out" | "-o" => out = Some(it.next().ok_or("--out needs a path")?.clone()),
            "--model" => model = Some(it.next().ok_or("--model needs a directory")?.clone()),
            "--feather" => feather = Some(radius_arg(it.next(), "--feather")?),
            "--blur" => blur = Some(radius_arg(it.next(), "--blur")?),
            "--help" | "-h" => {
                outln!("{}", help_page("camera-background"));
                return Ok(());
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    let image = image.ok_or("camera-background needs --image")?;
    let mode = mode.ok_or("camera-background needs --mode")?;
    // The engine's own parser, so `NORMAL`, ` normal ` and `none` are Normal here too: only the
    // modes that segment need the model.
    let mode = deckcraft_engine::model::CameraBackgroundMode::parse(&mode)
        .ok_or_else(|| format!("unknown --mode `{mode}`; use normal, removed, blur or custom"))?;
    let out = out.ok_or("camera-background needs --out")?;
    let bytes = read_picture(&image)?;
    let mut params = json!({"frame": deckcraft_engine::cmd::base64_encode(&bytes), "mode": mode.as_str()});
    if let Some(bg) = background {
        let bytes = read_picture(&bg)?;
        params["background"] = json!(deckcraft_engine::cmd::base64_encode(&bytes));
    }
    if let Some(c) = color {
        let ch: Vec<u8> = c.split(',').map(|v| v.trim().parse::<u8>().ok().ok_or("--color needs r,g,b (0..255)")).collect::<Result<_, _>>()?;
        if ch.len() != 3 {
            return Err("--color needs r,g,b (0..255)".into());
        }
        params["color"] = json!(ch);
    }
    if let Some(f) = feather {
        params["feather"] = json!(f);
    }
    if let Some(b) = blur {
        params["blur"] = json!(b);
    }
    let mut s = Session::with_new();
    if mode != deckcraft_engine::model::CameraBackgroundMode::Normal {
        let segmenter = match &model {
            Some(dir) => deckcraft_matte_rten::RtenSegmenter::load(&deckcraft_matte::manifest::MANIFEST.path_in(std::path::Path::new(dir))),
            None => deckcraft_matte_rten::RtenSegmenter::load_installed(),
        }
        .map_err(|e| {
            format!("{e}\nInstall the model under $DECKCRAFT_MODELS, the config models/ directory, beside the executable, or pass --model")
        })?;
        s.set_segmenter(Box::new(segmenter));
    }
    let answer = s.execute("cameo.backgroundPreview", &params).map_err(|e| e.to_string())?;
    let data = answer.get("image").and_then(Value::as_str).and_then(deckcraft_engine::cmd::base64_decode).ok_or("the preview returned no image")?;
    std::fs::write(&out, &data).map_err(|e| format!("{out}: {e}"))?;
    // The answer carries the composite's size; decoding the PNG again only to learn it would cost
    // another full decode for nothing.
    let w = answer.get("width").and_then(Value::as_u64).unwrap_or(0);
    let h = answer.get("height").and_then(Value::as_u64).unwrap_or(0);
    outln!("{out} ({w}×{h}, {} ms)", answer.get("ms").and_then(Value::as_u64).unwrap_or(0));
    Ok(())
}

/// Read a picture after checking its size and magic: a huge file or a non-picture is refused before
/// the bytes are read into memory and base64-encoded.
fn read_picture(path: &str) -> Result<Vec<u8>, String> {
    let limit = deckcraft_engine::cmd::cameo_background::MAX_INLINE_IMAGE_BYTES as u64;
    let size = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?.len();
    if size == 0 || size > limit {
        return Err(format!("{path} is {size} bytes; the pipeline accepts 1 to {limit} bytes"));
    }
    let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut bytes = Vec::new();
    std::io::Read::take(file, limit + 1).read_to_end(&mut bytes).map_err(|e| format!("{path}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{path} grew past the {limit} byte limit while it was read"));
    }
    let png = bytes.starts_with(&[0x89, b'P', b'N', b'G']);
    let jpeg = bytes.starts_with(&[0xFF, 0xD8]);
    if !png && !jpeg {
        return Err(format!("{path} is not a PNG or JPEG picture"));
    }
    Ok(bytes)
}

fn render(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut sample = false;
    let mut slide: Option<usize> = None;
    let mut all = false;
    let mut scale = 2.0;
    let mut edit = false;
    let mut transparent = false;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sample" => sample = true,
            "--transparent" => transparent = true,
            "--slide" => slide = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--slide needs a number")?),
            "--all" => all = true,
            "--edit" => edit = true,
            "--scale" => scale = it.next().and_then(|v| v.parse().ok()).ok_or("--scale needs a number")?,
            "--help" | "-h" => {
                outln!("{}", help_page("render"));
                return Ok(());
            }
            other if other.starts_with('-') => return Err(format!("unknown option `{other}`")),
            other
                if input.is_none()
                    && !sample
                    && !other.starts_with("--")
                    && out.is_none()
                    && !(other.ends_with(".png") || other.ends_with(".jpg"))
                    || (input.is_none() && !sample && std::path::Path::new(other).is_file()) =>
            {
                input = Some(other.to_string())
            }
            other => out = Some(other.to_string()),
        }
    }
    let out = out.ok_or("render needs an output path")?;
    let mut s = Session::new();
    install_model_loader(&mut s);
    open(&mut s, input.as_deref(), sample)?;
    let st = s.doc().map_err(|e| e.to_string())?;
    let n = st.doc.slides.len();
    let list = slide_indices(n, all, slide)?;
    if all {
        std::fs::create_dir_all(&out).map_err(|e| format!("{out}: {e}"))?;
    }
    for i in list {
        let (png, w, h) = deckcraft_engine::cmd::file::render_png_with(&st.doc, i, scale, edit, transparent);
        let path = if all { format!("{out}/slide-{:02}.png", i + 1) } else { out.clone() };
        std::fs::write(&path, png).map_err(|e| format!("{path}: {e}"))?;
        outln!("{path} ({w}×{h})");
    }
    Ok(())
}

/// Slides `--slide` asks for. `N` is a 0-based index, the same one `slide.go` uses.
/// `--all` still names files from 1 (`slide-01.png`), which is PowerPoint's slide number.
fn slide_indices(n: usize, all: bool, slide: Option<usize>) -> Result<Vec<usize>, String> {
    if all {
        return Ok((0..n).collect());
    }
    let i = slide.unwrap_or(0);
    if i >= n {
        return Err(missing_slide(i, n));
    }
    Ok(vec![i])
}

fn missing_slide(i: usize, n: usize) -> String {
    match n {
        0 => format!("no slide index {i} (this deck has no slides)"),
        1 => format!("no slide index {i} (this deck has 1 slide, index 0, which --all names slide-01.png)"),
        n => {
            let last = n - 1;
            format!(
                "no slide index {i} (this deck has {n} slides, numbered 0 through {last}; --all names them slide-01.png through slide-{n:02}.png)"
            )
        }
    }
}

/// Frames of slide N's transition (0-based N; from slide N-1, or black for the first slide) at
/// the given progress values. With several values, OUT gets `-t<value>` before its extension.
fn render_transition(args: &[String]) -> Result<(), String> {
    use deckcraft_engine::render;
    let mut input = None;
    let mut slide: Option<usize> = None;
    let mut ts: Vec<f64> = Vec::new();
    let mut width: Option<f64> = None;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--slide" => slide = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--slide needs a number")?),
            "--t" => {
                let v = it.next().ok_or("--t needs a value")?;
                for x in v.split(',') {
                    let t: f64 = x.trim().parse().map_err(|_| format!("bad --t value `{x}`"))?;
                    if !t.is_finite() {
                        return Err(format!("bad --t value `{x}`"));
                    }
                    ts.push(t);
                }
            }
            "--width" => {
                width = Some(it.next().and_then(|v| v.parse().ok()).filter(|w: &f64| w.is_finite() && *w >= 1.0).ok_or("--width needs pixels")?)
            }
            other if input.is_none() => input = Some(other.to_string()),
            other => out = Some(other.to_string()),
        }
    }
    let input = input.ok_or("render-transition needs a FILE")?;
    let out = out.ok_or("render-transition needs an output path")?;
    let i = slide.ok_or("render-transition needs --slide N")?;
    if ts.is_empty() {
        return Err("render-transition needs --t".into());
    }
    let paths = frame_paths(&out, &ts)?;
    let mut s = Session::new();
    open(&mut s, Some(&input), false)?;
    let st = s.doc().map_err(|e| e.to_string())?;
    let doc = &st.doc;
    let n = doc.slides.len();
    let Some(sl) = doc.slides.get(i) else { return Err(format!("no slide {i} (the deck has {n})")) };
    let sw = doc.slide_size.width.max(1.0);
    let w = width.unwrap_or(sw * 2.0).min(render::MAX_SIDE as f64);
    let opts = render::RenderOpts { scale: w / sw, ..Default::default() };
    let tr = sl.transition.clone().unwrap_or_default();
    // Render both slides once and composite every frame from them (morph re-renders per frame).
    let prev = i.checked_sub(1);
    let cached = (tr.kind != "morph").then(|| {
        let parts = render::uses_slide_parts(&tr.kind, &tr.option).then(|| render::SlideParts::render(doc, prev, i, &opts));
        (prev.map(|p| render::render_slide(doc, p, &opts)), render::render_slide(doc, i, &opts), parts)
    });
    let aspect = sw / doc.slide_size.height.max(1.0);
    for (t, path) in ts.iter().zip(&paths) {
        let img = match &cached {
            Some((old, new, parts)) => {
                render::composite_transition(old.as_ref(), new, parts.as_ref(), &render::transition_frame(&tr.kind, &tr.option, *t, aspect))
            }
            None => render::render_transition(doc, i, *t, &opts),
        };
        std::fs::write(path, img.to_png_at(render::dpi_for_scale(opts.scale))).map_err(|e| format!("{path}: {e}"))?;
        outln!("{path} ({}×{}) {} {} t={t}", img.width, img.height, tr.kind, tr.option);
    }
    Ok(())
}

/// Output path of each frame. A single frame goes to OUT; several get `-t<value>` (three decimals)
/// before the extension. Values that round to the same name would overwrite each other, so that is an error.
fn frame_paths(out: &str, ts: &[f64]) -> Result<Vec<String>, String> {
    if ts.len() == 1 {
        return Ok(vec![out.to_string()]);
    }
    let p = std::path::Path::new(out);
    let stem = p.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("frame");
    let mut paths: Vec<String> = Vec::with_capacity(ts.len());
    for t in ts {
        let path = p.with_file_name(format!("{stem}-t{t:.3}.png")).to_string_lossy().into_owned();
        if paths.contains(&path) {
            return Err(format!("--t values round to the same three decimals: more than one frame would be written to {path}"));
        }
        paths.push(path);
    }
    Ok(paths)
}

fn convert(args: &[String]) -> Result<(), String> {
    if args.first().is_some_and(|a| is_help(a)) {
        outln!("{}", help_page("convert"));
        return Ok(());
    }
    let (Some(input), Some(out)) = (args.first(), args.get(1)) else { return Err("convert needs IN and OUT".into()) };
    let fmt = output_format(out)?;
    let mut s = Session::new();
    open(&mut s, Some(input), false)?;
    let r = if matches!(fmt, "png" | "jpeg") {
        s.execute("file.export", &json!({"path": out, "slide": 0}))
    } else if fmt == "gif" {
        s.execute("file.export", &json!({"path": out}))
    } else {
        s.execute("file.saveAs", &json!({"path": out}))
    };
    r.map_err(|e| e.to_string())?;
    outln!("{out}");
    Ok(())
}

/// The format `convert`, `run --save` and `run --export` write to `path`, or an error naming the
/// supported extensions when `path`'s extension isn't one (rather than native bytes under that name).
fn output_format(path: &str) -> Result<&'static str, String> {
    use deckcraft_engine::cmd::file::{WRITABLE_EXTENSIONS, writable_format_for_path};
    writable_format_for_path(path).ok_or_else(|| {
        let ext = std::path::Path::new(path).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_else(|| "(none)".into());
        format!("{path}: unsupported output format {ext} (supported: .{})", WRITABLE_EXTENSIONS.join(", ."))
    })
}

enum CommandSource {
    Inline(String),
    File(String),
}

const MAX_COMMAND_FILE_LINE_BYTES: usize = 16 * 1024 * 1024;

fn read_command_file_line(reader: &mut impl std::io::BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    line.clear();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(!line.is_empty());
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let count = newline.unwrap_or(available.len());
        line.len().checked_add(count).filter(|length| *length <= MAX_COMMAND_FILE_LINE_BYTES).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, format!("command line exceeds {MAX_COMMAND_FILE_LINE_BYTES} byte limit"))
        })?;
        line.extend_from_slice(&available[..count]);
        reader.consume(count + usize::from(newline.is_some()));
        if newline.is_some() {
            return Ok(true);
        }
    }
}

/// The same command syntax and execution path for --cmd and each command-file line.
fn run_command(s: &mut Session, command: &str, print: bool) -> Result<(), String> {
    let (id, params) = match command.split_once('=') {
        Some((id, j)) => (id, serde_json::from_str::<Value>(j).map_err(|e| format!("{id}: bad JSON: {e}"))?),
        None => (command, json!({})),
    };
    let r = s.execute(id, &params).map_err(|e| e.to_string())?;
    if print {
        outln!("{id} → {r}");
    }
    Ok(())
}

fn run_command_file(s: &mut Session, path: &str, print: bool) -> Result<(), String> {
    use std::io::BufReader;

    let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    let mut line_number = 0usize;
    loop {
        line_number = line_number.checked_add(1).ok_or_else(|| format!("{path}: too many lines"))?;
        if !read_command_file_line(&mut reader, &mut bytes).map_err(|e| format!("{path}:{line_number}: {e}"))? {
            break;
        }
        let line = std::str::from_utf8(&bytes).map_err(|e| format!("{path}:{line_number}: invalid UTF-8: {e}"))?;
        let line = if line_number == 1 { line.trim_start_matches('\u{feff}') } else { line };
        let command = line.trim();
        if command.is_empty() || command.starts_with('#') {
            continue;
        }
        run_command(s, command, print).map_err(|e| format!("{path}:{line_number}: {e}"))?;
    }
    Ok(())
}

/// Give a headless session the installed camera-background model, lazily: `cameo.background.state`
/// answers from the file system and only a preview loads the model.
#[cfg(not(target_arch = "wasm32"))]
fn install_model_loader(s: &mut Session) {
    s.set_segmenter_loader(deckcraft_engine::SegmenterLoader {
        name: Box::new(deckcraft_matte_rten::RtenSegmenter::installed_name),
        load: Box::new(|| deckcraft_matte_rten::RtenSegmenter::load_installed().map(|seg| Box::new(seg) as Box<dyn deckcraft_matte::Segmenter>)),
        identity: Box::new(deckcraft_matte_rten::RtenSegmenter::installed_identity),
    });
}

/// The CLI has no model on wasm.
#[cfg(target_arch = "wasm32")]
fn install_model_loader(_s: &mut Session) {}

fn run(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut sample = false;
    let mut cmds = vec![];
    let mut save = None;
    let mut export = None;
    let mut export_params = json!({});
    let mut print = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--in" => input = Some(it.next().cloned().ok_or("--in needs a file")?),
            "--sample" => sample = true,
            "--cmd" => cmds.push(CommandSource::Inline(it.next().cloned().ok_or("--cmd needs COMMAND[=PARAMS]")?)),
            "--cmd-file" => cmds.push(CommandSource::File(it.next().cloned().ok_or("--cmd-file needs a file")?)),
            "--save" => save = Some(it.next().cloned().ok_or("--save needs a path")?),
            "--export" => export = Some(it.next().cloned().ok_or("--export needs a path")?),
            "--export-params" => {
                let j = it.next().ok_or("--export-params needs a JSON object")?;
                export_params = serde_json::from_str::<Value>(j).map_err(|e| format!("--export-params: bad JSON: {e}"))?;
                if !export_params.is_object() {
                    return Err("--export-params must be a JSON object".into());
                }
            }
            "--print" => print = true,
            "--help" | "-h" => {
                outln!("{}", help_page("run"));
                return Ok(());
            }
            other => return Err(format!("unknown option `{other}`")),
        }
    }
    for p in save.iter().chain(&export) {
        output_format(p)?;
    }
    let mut s = Session::new();
    install_model_loader(&mut s);
    open(&mut s, input.as_deref(), sample)?;
    for source in cmds {
        match source {
            CommandSource::Inline(command) => run_command(&mut s, &command, print)?,
            CommandSource::File(path) => run_command_file(&mut s, &path, print)?,
        }
    }
    if let Some(p) = save {
        s.execute("file.saveAs", &json!({"path": p})).map_err(|e| e.to_string())?;
    }
    if let Some(p) = export {
        export_params["path"] = json!(p);
        s.execute("file.export", &export_params).map_err(|e| e.to_string())?;
    } else if export_params != json!({}) {
        return Err("--export-params needs --export OUT".into());
    }
    Ok(())
}

fn describe(id: Option<&str>) -> Result<(), String> {
    if id.is_some_and(is_help) {
        outln!("{}", help_page("describe"));
        return Ok(());
    }
    let id = id.ok_or("describe needs a command id")?;
    let c = deckcraft_engine::find_command(id).ok_or_else(|| deckcraft_engine::EngineError::UnknownCommand(id.into()).to_string())?;
    let mut head = format!("{}: {}", c.id, c.label);
    if !c.menu.is_empty() {
        head.push_str(&format!(", in {}", c.menu.join(" ▸ ")));
    }
    if let Some(k) = c.shortcut {
        head.push_str(&format!(", shortcut {k}"));
    }
    outln!("{head}.\n");
    let (args, answer) = c.params.split_once('→').unwrap_or((c.params, ""));
    let parsed = deckcraft_engine::cmd::parse_params(c.params);
    match &parsed {
        Err(_) => outln!("Parameters: {}", args.trim()),
        Ok(params) if params.is_empty() => outln!("Takes no parameters."),
        Ok(params) => print_params(params),
    }
    let params = parsed.unwrap_or_default();
    if let Some(acts) = c.acts_on() {
        outln!("{acts}");
    }
    let remark = remark(args);
    if !remark.is_empty() {
        outln!("Note: {remark}");
    }
    if !answer.trim().is_empty() {
        outln!("Answers with {}.", answer.trim());
    }
    let bare = params.is_empty() || params.iter().any(|p| params.iter().filter(|q| q.object == p.object).all(|q| q.optional));
    let call = if bare { c.id.to_string() } else { format!("'{}={{…}}'", c.id) };
    outln!("\nRun it with: deckcraft-cli run --cmd {call}");
    Ok(())
}

fn print_params(params: &[deckcraft_engine::cmd::Param]) {
    let name = |p: &deckcraft_engine::cmd::Param| {
        let or = if p.or { "or " } else { "" };
        let optional = if p.optional { ", optional" } else { "" };
        format!("{or}{}{optional}", p.name)
    };
    let width = params.iter().map(|p| name(p).chars().count()).max().unwrap_or_default();
    let sets = params.iter().map(|p| p.object).max().unwrap_or_default() > 0;
    outln!("Parameters:");
    for (k, p) in params.iter().enumerate() {
        if sets && params.get(k.wrapping_sub(1)).is_none_or(|before| before.object != p.object) {
            outln!("  {}", if p.object == 0 { "either:" } else { "or:" });
        }
        let indent = if sets { "    " } else { "  " };
        outln!("{}", format!("{indent}{:<width$}  {}", name(p), p.about).trim_end());
    }
}

fn remark(args: &str) -> &str {
    let after = args.rfind('}').and_then(|i| args.get(i + 1..)).unwrap_or_default().trim().trim_start_matches('—').trim();
    after.strip_prefix('(').and_then(|n| n.strip_suffix(')')).unwrap_or(after)
}

#[cfg(not(target_arch = "wasm32"))]
fn control_token(flags: ControlOptions) -> Result<String, String> {
    let names = EnvNames::for_app("DECKCRAFT");
    let options = ControlOptions::resolve_tokens(flags, &names).map_err(|error| error.to_string())?;
    craft::automation::security::client_token(options.token.as_deref(), options.token_file.as_deref(), &FlagNames::default(), &names)
        .map_err(|error| error.to_string())
}

#[cfg(target_arch = "wasm32")]
fn app(_args: &[String]) -> Result<(), String> {
    Err("app: connecting to a desktop app requires a native build of deckcraft-cli".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn app(args: &[String]) -> Result<(), String> {
    use deckcraft_mcp::{Backend, Remote, control_addr};
    let mut port = deckcraft_mcp::DEFAULT_PORT.to_string();
    let mut method: Option<String> = None;
    let mut rest = vec![];
    let mut tokens = ControlOptions::default();
    let mut it = args.iter().cloned();
    while let Some(a) = it.next() {
        // PLAN: assumed ControlOptions::take_flag(&mut self, arg: &str, rest: &mut dyn Iterator<Item = String>) -> Result<bool, OptionsError> (platform-w1)
        if tokens.take_flag(&a, &mut it).map_err(|error| error.to_string())? {
            continue;
        }
        match a.as_str() {
            "--port" => port = it.next().ok_or("--port needs a value")?,
            "--method" => method = Some(it.next().ok_or("--method needs a name")?),
            "--help" | "-h" => {
                outln!("{}", help_page("app"));
                return Ok(());
            }
            other => rest.push(other.to_string()),
        }
    }
    let token = control_token(tokens)?;
    let mut r = Remote::connect(&control_addr(&port), &token).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("DeckCraft app on port {port} refused the control token: {e}")
        } else {
            format!("no DeckCraft app on port {port} ({e}); start it with `deckcraft --control {port}` and pass its token with --control-token-file PATH or --control-token TOKEN")
        }
    })?;
    let parse = |s: Option<&String>| -> Result<Value, String> {
        s.map(|j| serde_json::from_str(j).map_err(|e| format!("bad JSON: {e}"))).transpose().map(|v| v.unwrap_or(json!({})))
    };
    let v = match method {
        Some(m) => r.call(&m, parse(rest.first())?)?,
        None => {
            let id = rest.first().ok_or("app needs a COMMAND or --method")?;
            r.call("engine.execute", json!({"command": id, "params": parse(rest.get(1))?}))?
        }
    };
    outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    Ok(())
}

/// The stderr line `mcp --connect` prints: the flag works for one more release.
#[cfg(not(target_arch = "wasm32"))]
const CONNECT_DEPRECATED: &str = "deckcraft-cli: --connect is deprecated and will be removed in a later release; plain `deckcraft-cli mcp` finds the open DeckCraft window while AI agents are on in ArtCraft Launcher › Settings › AI agents";

/// Plain `mcp`'s window lookup: the agent settings in the app's settings folder `dir`, the
/// closed-app choice (`--when-closed` overrides the saved one) and the desktop app beside this CLI
/// to start.
#[cfg(not(target_arch = "wasm32"))]
fn live_backend(dir: std::path::PathBuf, when_closed: Option<craft::automation::agents::WhenAppClosed>) -> deckcraft_mcp::agents::LiveBackend {
    let mut cfg = deckcraft_mcp::agents::LiveConfig::new(dir, agent_settings::read_settings);
    cfg.when_closed = when_closed;
    cfg.launch = std::env::current_exe().ok().and_then(|cli| craft::automation::agents::launcher(&cli, deckcraft_mcp::agents::APP_EXE));
    // The closed-app headless sessions (including `mcp --when-closed headless`) need the same
    // lazy loader as `--headless`, or a Removed/Blur/Custom preview reports no segmentation.
    cfg.headless = Box::new(|roots| {
        let mut h = deckcraft_mcp::Headless::with_document().with_automation_roots(roots);
        install_model_loader(&mut h.session);
        h
    });
    deckcraft_mcp::agents::LiveBackend::new(cfg)
}

/// `mcp`: the open DeckCraft window while the person lets agents use it (the ArtCraft Launcher's
/// switch), found through its connection file on every tool call, otherwise a headless session
/// (`deckcraft_mcp::agents`). `--headless`, `--sample` and the automation roots always run headless.
/// `--connect PORT` drives an app started with `deckcraft --control PORT` (deprecated).
fn mcp(args: &[String]) -> Result<(), String> {
    use deckcraft_engine::file_access::{self, AutomationRoots};
    use deckcraft_mcp::{Backend, Headless, Server};
    #[cfg(not(target_arch = "wasm32"))]
    use deckcraft_mcp::{Remote, control_addr};
    let mut connect: Option<String> = None;
    let mut sample = false;
    let mut headless = false;
    let mut when_closed: Option<String> = None;
    #[cfg(not(target_arch = "wasm32"))]
    let mut tokens = ControlOptions::default();
    let mut roots_args = automation_args::AutomationArgs::new(None, None);
    let mut it = args.iter().cloned();
    while let Some(a) = it.next() {
        if roots_args.consume(&a, &mut it)? {
            continue;
        }
        #[cfg(not(target_arch = "wasm32"))]
        // PLAN: assumed ControlOptions::take_flag(&mut self, arg: &str, rest: &mut dyn Iterator<Item = String>) -> Result<bool, OptionsError> (platform-w1)
        if tokens.take_flag(&a, &mut it).map_err(|error| error.to_string())? {
            continue;
        }
        match a.as_str() {
            "--connect" => connect = Some(it.next().ok_or("--connect needs a port or host:port")?),
            "--sample" => sample = true,
            "--headless" => headless = true,
            "--when-closed" => when_closed = Some(it.next().ok_or("--when-closed needs launch, headless or error")?),
            flag if flag.starts_with("--when-closed=") => when_closed = flag.strip_prefix("--when-closed=").map(str::to_owned),
            "--help" | "-h" => {
                outln!("{}", help_page("mcp"));
                return Ok(());
            }
            other => return Err(format!("unknown mcp option `{other}`")),
        }
    }
    let roots = AutomationRoots::new(&roots_args.read_roots, &roots_args.write_roots)?;
    if roots.is_some() && connect.is_some() {
        return Err("--automation-read-root and --automation-write-root confine the in-process server; a running app is not confined by them, \
so drop --connect (or use --connect without the roots)"
            .into());
    }
    if headless && connect.is_some() {
        return Err("--headless runs without a window and --connect drives one: give one of them".into());
    }
    #[cfg(not(target_arch = "wasm32"))]
    let when_closed = match when_closed.as_deref() {
        None => None,
        Some(choice) => {
            let parsed = craft::automation::agents::WhenAppClosed::parse(choice)
                .ok_or_else(|| format!("--when-closed must be launch, headless or error, not `{choice}`"))?;
            if connect.is_some() || headless || sample || roots.is_some() {
                return Err(
                    "--when-closed is for the open window of plain `mcp`; --connect, --headless, --sample and the automation roots never use it"
                        .into(),
                );
            }
            Some(parsed)
        }
    };
    #[cfg(target_arch = "wasm32")]
    if when_closed.is_some() {
        return Err("--when-closed needs a native build of deckcraft-cli".into());
    }
    // Plain `mcp`: the open window while agents may use it, found through the settings folder.
    #[cfg(not(target_arch = "wasm32"))]
    if connect.is_none() && !headless && !sample && roots.is_none() {
        let dir = platform_dir::platform_dir(|key| std::env::var_os(key));
        if let Some(dir) = dir {
            let mut server = Server::new(Box::new(live_backend(dir, when_closed)));
            let stdin = std::io::stdin();
            return server.serve(stdin.lock(), std::io::stdout()).map_err(|e| e.to_string());
        }
        // No settings folder (no home folder): no window can be found either.
    }
    let backend: Box<dyn Backend> = match connect {
        Some(c) => {
            #[cfg(target_arch = "wasm32")]
            return Err(format!("can't connect to the app at {c}: connected MCP requires a native build of deckcraft-cli"));
            #[cfg(not(target_arch = "wasm32"))]
            {
                eprintln!("{CONNECT_DEPRECATED}");
                let token = control_token(tokens)?;
                Box::new(Remote::connect(&control_addr(&c), &token).map_err(|e| format!("can't reach the app at {c}: {e}"))?)
            }
        }
        None => {
            let mut h = Headless::new();
            // `cameo.backgroundPreview` runs offscreen in this session: let it find the model the
            // user installed. The loader runs on the first preview, not at startup.
            install_model_loader(&mut h.session);
            // `--sample` is the operator's own choice, made before the roots come into force.
            if sample {
                deckcraft_engine::sample::open_sample(&mut h.session).map_err(|e| e.to_string())?;
            }
            if let Some(roots) = roots {
                // Every thread of this process, not only the server's: nothing reaches past the roots.
                file_access::confine_process(roots.clone());
                let show = |roots: Vec<String>| if roots.is_empty() { "none".to_string() } else { roots.join(", ") };
                eprintln!(
                    "deckcraft-cli: files confined: read roots {}, write roots {}",
                    show(roots.read_roots().map(|r| r.display().to_string()).collect()),
                    show(roots.write_roots().map(|r| r.display().to_string()).collect())
                );
                h = h.with_automation_roots(Some(roots));
            }
            Box::new(h)
        }
    };
    let mut server = Server::new(backend);
    let stdin = std::io::stdin();
    server.serve(stdin.lock(), std::io::stdout()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn timing_summary_keeps_median_and_max_from_one_population() {
        let slide_medians = [8.99, 16.565];
        let whole_deck = summarize_ms(vec![17.0, 18.0, 16.0]);
        assert_eq!(whole_deck, (17.0, 18.0));
        assert!(whole_deck.1 >= whole_deck.0);
        assert!(slide_medians.iter().sum::<f64>() > whole_deck.1, "fixture must expose summing independent slide medians");
        assert_eq!(summarize_ms(vec![]), (0.0, 0.0));
    }

    #[test]
    fn render_help_prints_usage_and_writes_nothing() {
        assert!(render(&args(&["--help"])).is_ok());
        assert!(render(&args(&["-h"])).is_ok());
        assert!(!std::path::Path::new("--help").exists());
    }

    #[test]
    fn render_rejects_unknown_flag() {
        let err = render(&args(&["--sample", "--scael", "2", "out.png"])).unwrap_err();
        assert_eq!(err, "unknown option `--scael`");
        assert!(!std::path::Path::new("--scael").exists());
    }

    #[test]
    fn other_subcommands_accept_help() {
        assert!(info(&args(&["--help"])).is_ok());
        assert!(convert(&args(&["-h"])).is_ok());
        assert!(run(&args(&["--help"])).is_ok());
        assert!(describe(Some("--help")).is_ok());
        assert!(mcp(&args(&["-h"])).is_ok());
    }

    #[test]
    fn render_refuses_an_unknown_option_instead_of_writing_it_as_a_file() {
        let out = std::env::temp_dir().join("deckcraft-cli-unknown-option.png");
        let _ = std::fs::remove_file(&out);
        for flag in ["--bogus", "-x"] {
            let args: Vec<String> = ["--sample", flag, &out.to_string_lossy()].iter().map(|a| a.to_string()).collect();
            let e = render(&args).unwrap_err();
            assert!(e.contains(&format!("unknown option `{flag}`")), "{flag}: {e}");
            assert!(!out.exists(), "{flag}: rendered anyway");
        }
    }

    /// `render --transparent` leaves the slide background out (#784): the corner is transparent.
    #[test]
    fn render_transparent_leaves_the_background_out() {
        let dir = std::env::temp_dir().join(format!("deckcraft-cli-transparent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let alpha = |path: &std::path::Path| deckcraft_engine::render::decode_image(&std::fs::read(path).unwrap()).unwrap().get_pixel(1, 1).0[3];
        let opaque = dir.join("opaque.png");
        render(&args(&["--sample", "--scale", "0.25", &opaque.to_string_lossy()])).unwrap();
        assert_eq!(alpha(&opaque), 255);
        let clear = dir.join("clear.png");
        render(&args(&["--sample", "--transparent", "--scale", "0.25", &clear.to_string_lossy()])).unwrap();
        assert_eq!(alpha(&clear), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `run --export OUT.gif --export-params JSON` and `convert IN OUT.gif` write animated GIFs.
    #[test]
    fn exports_an_animated_gif() {
        let dir = std::env::temp_dir().join(format!("deckcraft-cli-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gif = dir.join("sample.gif").to_string_lossy().to_string();
        let deck = dir.join("sample.deckcraft").to_string_lossy().to_string();
        let params = r#"{"width": "small", "secondsPerSlide": 2, "loop": false, "slides": [0, 1]}"#;
        run(&args(&["--sample", "--save", &deck, "--export", &gif, "--export-params", params])).unwrap();
        let bytes = std::fs::read(&gif).unwrap();
        assert!(bytes.starts_with(b"GIF89a"));
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 640, "small = 640 px wide");
        assert!(!bytes.windows(11).any(|w| w == b"NETSCAPE2.0"), "play once: no loop block");

        let gif2 = dir.join("converted.gif").to_string_lossy().to_string();
        convert(&args(&[&deck, &gif2])).unwrap();
        let bytes = std::fs::read(&gif2).unwrap();
        assert!(bytes.starts_with(b"GIF89a") && bytes.windows(11).any(|w| w == b"NETSCAPE2.0"), "loops forever by default");

        // Bad options are errors, not panics.
        let bad = dir.join("bad.gif").to_string_lossy().to_string();
        assert!(run(&args(&["--sample", "--export", &bad, "--export-params", r#"{"width": 1e9}"#])).is_err());
        assert!(run(&args(&["--sample", "--export", &bad, "--export-params", "[1]"])).is_err());
        assert!(run(&args(&["--sample", "--export-params", "{}"])).is_ok());
        assert!(run(&args(&["--sample", "--export-params", r#"{"width": 64}"#])).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 1x1 RGBA PNG: the preview needs a real image, not a placeholder file.
    const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

    /// A unique, cleared temporary directory, removed by the caller: a pid alone collides across
    /// runs and leaves stale files behind.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("deckcraft-cli-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Width and height from a PNG's IHDR, without an image decoder.
    fn png_size(bytes: &[u8]) -> (u32, u32) {
        assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A], "not a PNG");
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        (w, h)
    }

    fn write_one_pixel(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, deckcraft_engine::cmd::base64_decode(ONE_PIXEL_PNG).expect("png")).expect("write");
        path
    }

    fn camera_background_args(dir: &std::path::Path, mode: &str, extra: &[&str]) -> Vec<String> {
        let image = write_one_pixel(dir, "in.png");
        let out = dir.join(format!("out-{}.png", mode.trim().replace(' ', "_")));
        let mut a = vec![
            "--image".to_string(),
            image.to_string_lossy().to_string(),
            "--mode".into(),
            mode.into(),
            "--out".into(),
            out.to_string_lossy().to_string(),
        ];
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    }

    /// Normal mode writes the frame's composite and prints the size the answer reported.
    #[test]
    fn camera_background_writes_the_preview_at_the_frame_size() {
        let dir = temp_dir("normal-writes");
        let a = camera_background_args(&dir, "normal", &[]);
        camera_background(&a).expect("normal preview");
        let out = dir.join("out-normal.png");
        let bytes = std::fs::read(&out).expect("the output exists");
        assert_eq!(png_size(&bytes), (1, 1), "the composite keeps the frame's size");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The replacement picture, colour, feather and blur arguments all parse and reach the command:
    /// on a host without the model the run then stops at the model sentence, not at an argument.
    #[test]
    fn camera_background_parses_a_background_colour_feather_and_blur() {
        let dir = temp_dir("custom");
        let bg = write_one_pixel(&dir, "bg.png");
        let bg = bg.to_string_lossy().to_string();
        let a = camera_background_args(&dir, "custom", &["--background", &bg, "--color", "10,20,30", "--feather", "4", "--blur", "8"]);
        match camera_background(&a) {
            // A host with the model installed exports the picture.
            Ok(()) => {
                let bytes = std::fs::read(dir.join("out-custom.png")).expect("the output exists");
                assert_eq!(png_size(&bytes), (1, 1));
            }
            // Without it, every argument was still accepted: the failure names the model.
            Err(e) => assert!(e.contains("Install the model"), "{e}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Missing and unknown arguments are errors with the argument's name, and nothing is written.
    #[test]
    fn camera_background_names_missing_and_unknown_arguments() {
        let dir = temp_dir("args");
        let err = camera_background(&[]).unwrap_err();
        assert!(err.contains("--image"), "{err}");
        let mut a = camera_background_args(&dir, "normal", &[]);
        a.push("--nope".into());
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("unknown argument"), "{err}");
        let a = camera_background_args(&dir, "normal", &["--feather", "wide"]);
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("--feather needs a number"), "{err}");
        let a = vec!["--image".to_string(), "in.png".into(), "--mode".into()];
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("--mode"), "{err}");
        assert!(!dir.join("out-normal.png").exists(), "a failed run wrote nothing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that is not a picture is refused before it is read into the command, and the --model
    /// path reports the install sentence when the directory holds no model.
    #[test]
    fn camera_background_refuses_a_non_picture_and_names_a_missing_model() {
        let dir = temp_dir("inputs");
        let text = dir.join("notes.txt");
        std::fs::write(&text, b"not a picture").expect("text");
        let a = vec![
            "--image".to_string(),
            text.to_string_lossy().to_string(),
            "--mode".into(),
            "normal".into(),
            "--out".into(),
            dir.join("o.png").to_string_lossy().to_string(),
        ];
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("PNG or JPEG"), "{err}");

        let empty = dir.join("no-model");
        std::fs::create_dir_all(&empty).expect("dir");
        let empty = empty.to_string_lossy().to_string();
        let a = camera_background_args(&dir, "removed", &["--model", &empty]);
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("Install the model"), "{err}");
        assert!(!dir.join("out-removed.png").exists(), "no output without a model");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `10,x,20,30` is three parseable channels; the old parser dropped `x` and used `[10,20,30]`.
    #[test]
    fn camera_background_rejects_a_colour_channel_it_cannot_parse() {
        let dir = temp_dir("colour");
        let a = camera_background_args(&dir, "normal", &["--color", "10,x,20,30"]);
        let err = camera_background(&a).unwrap_err();
        assert!(err.contains("--color"), "{err}");
        assert!(!dir.join("out-normal.png").exists(), "nothing was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `NaN` and `inf` parse as `f64` but disappear through `json!`, so the engine would substitute
    /// the default and report success: the CLI must refuse them as argument errors.
    #[test]
    fn camera_background_rejects_non_finite_radii() {
        let dir = temp_dir("non-finite");
        for (flag, value) in [("--feather", "NaN"), ("--feather", "inf"), ("--feather", "-inf"), ("--blur", "NaN"), ("--blur", "inf")] {
            let a = camera_background_args(&dir, "normal", &[flag, value]);
            let err = camera_background(&a).unwrap_err();
            assert!(err.contains("finite"), "{flag} {value}: {err}");
            assert!(!dir.join("out-normal.png").exists(), "{flag} {value} wrote nothing");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine's aliases decide whether a model is needed: `none` and any case of Normal are
    /// Normal, so the command succeeds with no model installed.
    #[test]
    fn camera_background_treats_none_and_case_aliases_as_normal() {
        let dir = temp_dir("aliases");
        for mode in ["none", "Normal", " NORMAL "] {
            let a = camera_background_args(&dir, mode, &[]);
            camera_background(&a).unwrap_or_else(|e| panic!("{mode}: {e}"));
        }
        let err = camera_background(&camera_background_args(&dir, "magic", &[])).unwrap_err();
        assert!(err.contains("unknown --mode"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod slide_index_tests {
    use super::{missing_slide, slide_indices};

    #[test]
    fn slide_numbers_start_at_zero_and_files_at_one() {
        assert_eq!(slide_indices(8, false, None).ok().as_deref(), Some(&[0][..]));
        assert_eq!(slide_indices(8, false, Some(0)).ok().as_deref(), Some(&[0][..]));
        assert_eq!(slide_indices(8, false, Some(7)).ok().as_deref(), Some(&[7][..]));
        assert_eq!(slide_indices(8, true, None).ok().as_deref(), Some(&[0, 1, 2, 3, 4, 5, 6, 7][..]));
        let err = slide_indices(8, false, Some(8)).err().unwrap_or_default();
        assert!(!err.is_empty(), "index 8 was accepted");
        assert!(err.contains("numbered 0 through 7"), "{err}");
        assert!(err.contains("slide-01.png"), "{err}");
        assert!(err.contains("slide-08.png"), "{err}");
        assert!(missing_slide(0, 0).contains("no slides"));
        assert!(missing_slide(1, 1).contains("index 0"));
    }
}

#[cfg(test)]
mod frame_path_tests {
    use super::frame_paths;

    #[test]
    fn single_frame_uses_out_as_is() {
        assert_eq!(frame_paths("a/b.png", &[0.5]), Ok(vec!["a/b.png".to_string()]));
    }

    #[test]
    fn frames_get_distinct_names() {
        let paths = frame_paths("f.png", &[0.0, 0.25, 1.0]).unwrap_or_default();
        assert_eq!(paths, ["f-t0.000.png", "f-t0.250.png", "f-t1.000.png"]);
    }

    #[test]
    fn values_rounding_to_one_name_are_rejected() {
        assert!(frame_paths("f.png", &[0.1001, 0.1002]).is_err());
        assert!(frame_paths("f.png", &[0.5, 0.5]).is_err());
    }
}
