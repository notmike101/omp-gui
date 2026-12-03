# Offline desktop visual acceptance

From the repository root on Windows, run the synthetic task flows and generate the PNGs. Use the pinned Rust toolchain with the locked Cargo dependencies cached locally, plus a Python environment with pywin32 and Pillow installed.

```powershell
cargo test --locked --offline --bin omp-gui desktop::visual_fixture::
py -3 tests/desktop_visual.py
```

The first command exercises session switching, draft submission and acknowledgment, compact tool navigation, keyboard focus, reconnect with an unsent draft, pending approval controls, staging a selected hunk, and confirming or cancelling discard. The Review tests locate each rendered control by its accessibility label and supply pointer events directly to egui. For both the entire file and one hunk, opening the confirmation and choosing **Cancel** produce zero writes. Choosing **Discard** produces exactly one confirmed in-memory request with the selected path, token and, for a hunk, its ID.

The second command builds the ignored native test offline, pins a copy of that executable for the run, creates a uniquely named inactive Win32 desktop, and uses the existing native providers launcher to start each capture there. Before creating a window, the Rust test verifies its Win32 thread desktop name against the generated name and the input desktop. The runner checks the input desktop before and after each capture and closes the child and desktop handles. It never switches desktops or sends system input.

The capture app calls the real workbench draw method with a synthetic client state, in-memory channels, fixed accessibility preferences and no state store. The fixture starts no worker thread, host, engine or local server. A viewport screenshot callback writes a temporary RGB PPM. Pillow checks its pixel dimensions and color variation, then encodes the original pixels as PNG.

## Capture matrix

| Scene | Logical viewport in points | Theme | Application scale | PNGs |
| --- | --- | --- | --- | ---: |
| File watcher discussion, fenced Rust code, current model and draft | 820 × 700, 1280 × 800, 1440 × 900 | Light and dark | 100%, 125%, 150% | 18 |
| Review with selected file, stage actions and unified diff | All three | Light and dark | 100% | 6 |
| Empty workbench | All three | Light and dark | 100% | 6 |
| File browser and terminal with synthetic PowerShell output | 820 × 700 light, 1280 × 800 dark | Light and dark | 100% | 4 |
| Dedicated Settings with synthetic OMP options | 820 × 700 light, 1280 × 800 dark | Light and dark | 100% | 2 |
| High-contrast discussion | 1280 × 800 | Dark | 100% | 1 |

The filename records the logical viewport and percentage. For example, `discussion-light-1280x800-125.png` contains 1600 × 1000 native pixels. The fixture normalizes pixels per point for deterministic scale coverage across Windows display settings. Font and OpenGL driver versions can affect rasterization.

PNGs are written to the git-ignored `artifacts/desktop/workbench/` directory. Pass `--output <directory>` to choose another destination. Use the 820-point Review image to inspect the full-width tool and the larger Review images to inspect the dock. The dimension and color checks detect invalid captures. Visual layout judgments remain a review of the generated images.

## Conversation density

Run `py -3 tests/desktop_density.py` to compare the desktop before the redesign with the current tree. It measures an 80-message in-memory conversation at 100% scale with the same code blocks, draft, and two sessions sharing a checkout. Projects is open and Review is closed in both builds. The composer measurement includes the entire bottom panel.

| Logical viewport | Transcript height before / after | Composer panel before / after | Complete messages before / after | Fully visible prose and code lines before / after |
| --- | ---: | ---: | ---: | ---: |
| 820 × 700 | 357 / 556 | 189 / 84 | 2 / 6 | 6 / 14 |
| 1280 × 800 | 484 / 656 | 162 / 84 | 3 / 6 | 8 / 18 |
| 1440 × 900 | 584 / 756 | 162 / 84 | 4 / 8 | 9 / 20 |
