"""Measure the pinned baseline and working discussion layouts with the same disconnected egui fixture."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "artifacts/desktop/workbench/density"
GIT = ["node", "D:/github-agent/identity.mjs", "git"]
BASELINE = "ededc45d9d214459c819d34a0ab5c8f1c6bc2e6c"
INPUTS = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "src", "mobile"]
TEST = "desktop::density::measure"
ENC = "utf-8"


def replace_once(text, old, new):
    assert text.count(old) == 1, old
    return text.replace(old, new)


def edit(path, fn):
    path.write_text(fn(path.read_text(encoding=ENC)), encoding=ENC)


def isolate_head(desktop):
    # Introduce just the disconnected worker and a constructor for injected state.
    worker = (ROOT / "src/desktop/api.rs").read_text(encoding=ENC)
    stub = worker[worker.index("    #[cfg(all(test, windows))]\n    pub(super) fn disconnected"):
                  worker.index("    pub(super) fn start(ctx:")]
    edit(desktop / "api.rs", lambda t: replace_once(t, "impl Worker {", "impl Worker {\n" + stub))

    def constructor(t):
        start = t.index("        ctx.set_theme(local.view.theme.preference());")
        end = t.index("        app.connect();", start)
        body = t[start:end].replace("let system_accessibility = native::system_accessibility();", "")
        body = replace_once(body, "let mut app = Self {", "Self {")
        body = replace_once(body, "worker: api::Worker::start(ctx.clone()),", "worker,")
        body = body.rstrip().removesuffix(";")
        return t + """
impl Desktop {
    fn with_state(ctx: egui::Context, worker: api::Worker, local: ClientState,
                  store: Option<StateStore>, system_accessibility: native::SystemAccessibility) -> Self {
""" + body + "\n    }\n}\n"

    edit(desktop / "mod.rs", constructor)


def fixture():
    source = (ROOT / "src/desktop/visual_fixture.rs").read_text(encoding=ENC)
    data = source[source.index("const SESSION:"):source.index("    let file = json!")]
    data = replace_once(data, "].into_iter().enumerate()", "].into_iter().cycle().take(80).enumerate()")
    return "use super::*;\n" + data + r"""
    app.local.view.navigator_open = true;
    app.local.view.side_open = false;
    (app, requests)
}

#[test]
fn measure() {
    for (w, h) in [(820, 700), (1280, 800), (1440, 900)] {
        let ctx = egui::Context::default();
        render::install(&ctx);
        let (mut app, _channel) = fixture(ctx.clone(), "discussion", state::Theme::Dark);
        assert_eq!(app.transcripts[SESSION].messages.len(), 80);
        for frame in 0..32 {
            println!("FRAME {w} {h} {frame}");
            let mut output = ctx.run_ui(egui::RawInput {
                time: Some(frame as f64 / 60.0),
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO,
                    egui::vec2(w as f32, h as f32))),
                ..Default::default()
            }, |ui| app.draw(ui));
            output.textures_delta.clear();
            let viewport = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("density-viewport"))).unwrap();
            let (mut prose, mut code) = (0, 0);
            for shape in &output.shapes {
                let egui::Shape::Text(text) = &shape.shape else { continue };
                let count = match text.galley.text().trim() {
                    "Saving a file triggers two rebuilds. Can we coalesce watcher events without losing a rename?"
                    | "Coalesce within one batch"
                    | "The editor writes a temporary file, then renames it. Queue each destination path once and drain the batch after the debounce interval."
                    | "A second save after the drain still schedules a new build."
                    | "Please cover a burst of writes and a rename in the same directory."
                    | "Added both cases. The burst rebuilds once, and the rename rebuilds the destination." => &mut prose,
                    "for path in pending.drain() {\n    rebuild(path);\n}" => &mut code,
                    _ => continue,
                };
                let clip = shape.clip_rect.intersect(viewport);
                *count += text.galley.rows.iter().filter(|row| {
                    !row.glyphs.is_empty() && clip.contains_rect(row.rect().translate(text.pos.to_vec2()))
                }).count();
            }
            println!("LINES {prose} {code}");
        }
    }
}
"""


def probes(desktop):
    def composer(t):
        mark = 'Panel::bottom("composer")'
        t = replace_once(t, mark, "let density_panel = " + mark)
        end = t.index("            });", t.index(mark)) + len("            });")
        return t[:end] + '\n        println!("PANEL {}", density_panel.response.rect.height());' + t[end:]

    def transcript(t):
        start = t.index("let output = area\n")
        end = t.index("        if transcript.snapshot_ready", start)
        return t[:end] + """
        let view_top = output.state.clamped_offset().y;
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("density-viewport"), output.inner_rect));
        let view_bottom = view_top + output.inner_rect.height();
        let mut whole = 0;
        let mut visible = 0.0;
        for row in 0..count {
            let top = heights.top(row);
            let bottom = heights.top(row + 1);
            let overlap = (bottom.min(view_bottom) - top.max(view_top)).max(0.0);
            visible += overlap / (bottom - top);
            if top >= view_top - 0.01 && bottom <= view_bottom + 0.01 { whole += 1; }
        }
        println!("VIEW {} {} {} {} {}", output.inner_rect.width(), output.inner_rect.height(),
            whole, visible, (heights.top(count) - view_bottom).abs());
""" + t[end:]

    edit(desktop / "view.rs", composer)
    edit(desktop / "transcript_view.rs", transcript)
    edit(desktop / "mod.rs", lambda t: t + "\n#[cfg(test)]\nmod density;\n")


def measure(tree, label, data):
    desktop = tree / "src/desktop"
    if label == "head":
        isolate_head(desktop)
    (desktop / "density.rs").write_text(data, encoding=ENC)
    probes(desktop)
    run = subprocess.run(["cargo", "test", "--offline", "--locked", "--bin", "omp-gui", "--",
                          "--exact", TEST, "--nocapture"], check=True, cwd=tree,
                         env={**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target")},
                         stdout=subprocess.PIPE, text=True)
    rows = []
    frames = re.findall(r"FRAME (\d+) (\d+) (\d+)\s+PANEL ([.\d]+)\s+VIEW ([.\d ]+)\s+LINES (\d+) (\d+)", run.stdout)
    assert len(frames) == 96, run.stdout[-2000:]
    for i in [31, 63, 95]:
        w, h, _, panel, view, prose, code = frames[i]
        assert frames[i-1][3:] == frames[i][3:], "Unsettled layout"
        lane, height, whole, visible, gap = map(float, view.split())
        assert gap <= 1.0, (label, w, h, "scroll offset is not at end", gap)
        rows.append(dict(size=f"{w}x{h}", lane_width=lane, transcript_height=height,
                         composer_height=float(panel), whole_messages=int(whole),
                         visible_message_equivalents=visible, full_prose_lines=int(prose),
                         full_code_lines=int(code)))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stdout-only", action="store_true", help="Leave the saved report untouched")
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    data = fixture()
    report = dict(baseline=BASELINE, fixture_sha256=hashlib.sha256(data.encode()).hexdigest(),
                  setup="80 messages, 20 repeats of four-message visual discussion fixture; same one-line draft, shared checkout; navigator open, review closed; dark theme, scale 1, bottom pinned")
    with tempfile.TemporaryDirectory(dir=OUT, prefix="copies-") as tmp:
        base = Path(tmp)
        archive = base / "head.zip"
        subprocess.run(GIT + ["archive", "--format=zip", f"--output={archive}", BASELINE, "--", *INPUTS],
                       cwd=ROOT, check=True)
        with zipfile.ZipFile(archive) as zip_file:
            zip_file.extractall(base / "head")
        current = base / "working"
        current.mkdir()
        for name in INPUTS:
            path = ROOT / name
            if path.is_dir():
                shutil.copytree(path, current / name)
            else:
                shutil.copy2(path, current / name)
        for label in ["head", "working"]:
            report[label] = measure(base / label, label, data)
    result = json.dumps(report, indent=2)
    if not args.stdout_only:
        (OUT / "comparison.json").write_text(result + "\n", encoding=ENC)
    print(result)


if __name__ == "__main__":
    main()
