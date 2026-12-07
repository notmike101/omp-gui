# Parity inventory: pinned TUI vs desktop

Reference: OMP 19.3.0 TUI (commit `828ffec`), pinned tree at `target/omp-upstream-parity`. The companion engine in `packaging/omp-rpc-mcp-19.3.0.patch` exposes TUI facilities over the host protocol so the desktop can mirror them natively. This inventory records what is native, what is palette passthrough, and the known deviations. Audit basis: full scan of `packages/coding-agent/src/slash-commands/builtin-*.ts`, the command controller, CLI flag tables, and the settings registry; line numbers are from the pinned tree.

Legend: **N** = native desktop UI · **P** = palette passthrough (inserts `/name ` into the composer draft) · **M** = missing.

## Plan mode (native, this build)

The desktop plan-review dialog (`src/desktop/view.rs`, companion `src/modes/rpc/rpc-plan.ts`) mirrors the TUI `/plan-review` overlay:

- Plan text is editable in the dialog; an inline edit is written to the plan file before the decision is applied (the TUI mirrors in-overlay edits to disk the same way).
- Execution role tiers come from the session's model roles (`planOptions.tiers`, `tierIndex`, `restoredTierIndex`, `contextUsage`). Choosing a tier executes the approved plan with that role's model; the TUI cycles roles with Enter in the review overlay.
- Context choice: execute with fresh, compacted, or cancelled context (`contextChoices`). "Approve and keep context" is disabled while the selected tier's context window cannot hold the current usage.
- Pause/resume/discard: `set_plan_mode` with `enabled: false` pauses an active plan (`planPaused` in state and the desktop transcript); enabling again resumes; a second disable discards. The desktop transcript shows a "Plan paused" badge with a **Discard** button for that second disable. Goal create/replace/guide operations are blocked while a plan is enabled or paused.
- Deferred execution: execution runs after the planning turn settles (`#afterTurn`), matching the TUI's post-turn handoff.
- Plan review annotations: notes anchor to selected plan text or to the line under a collapsed cursor (the TUI review's line annotations); sections can be marked for removal ("Remove sections"). Refine/Save merge notes and removals into the TUI's feedback format (`Refinement feedback on the plan:` with `## section`, `> "quote"` / `> Line: ...`, `- note`, fenced multi-line notes). Notes are keyed by the plan's save path (they survive refine → re-review of the same path) and are cleared when a decision leaves the dialog.
- Session-name seeding: the companion seeds the session name from the plan title (`humanizePlanTitle`); set `PI_NO_TITLE` to opt out.

Verified by `tests/mcp_e2e.py` against a synthetic provider: tier assertion (`default`/`slow` from `modelRoles`), execute-with-role switching the active model, inline edit reaching the plan file, and pause/resume/discard transitions.

## Vibe mode (native, this build)

The desktop `/vibe` toggle mirrors the TUI's `/vibe` through the companion `set_vibe_mode` RPC command:

- Entering swaps the session toolset for the worker-director set (`read`, `todo` when built in, plus `vibe_spawn`/`vibe_send`/`vibe_wait`/`vibe_kill`/`vibe_list`) and activates the vibe session registry scope; the previous toolset is restored on exit.
- Entry is gated on plan mode and goal mode ("Exit plan mode first." / "Exit goal mode first."), matching the TUI.
- `get_state` reports `vibeMode`; the host `/events` page advertises `vibe_supported`; the desktop transcript shows a "Vibe mode" badge and the palette lists "Vibe mode (/vibe)".

Verified by `tests/mcp_e2e.py --vibes` against a synthetic provider: the plan gate rejects entry, the active toolset swaps (vibe tools present, `write` absent) and is restored after exit, and the provider sees the reduced toolset during a vibe-mode turn.

## Slash-command coverage

- Modes: security **N** (Settings), settings **N**, setup **N** (Providers), plan **N** (plan review dialog), plan-review **N**, vibe **N** (worker-director toggle), goal **N** (goals dialog), guided-goal **N** (guided-goal button), loop **P**, queue **P**, model/switch/fast/ultrafast/slow/skillful/extended-context/computer/ratchet/prewalk/modelpreset/effort **P**.
- Session: todo/session/jobs/usage/stats/changelog/tools/context/hub **P**, hotkeys **N** (native hotkeys sheet), extensions **N** (native extension views + passthrough), agents **N** (subagents panel), git **P** (native Git review button), local/branch/fork/tree/login/logout **P**, mcp **N** (management MCP kinds).
- Collab: advisor/export/trace/dump/share/collab/join/leave **P**.
- Control: force/live/record/pause/forget-approvals **P**, quit **N** (window close).
- Lifecycle: ssh **P**, new/clear/resume **N** (desktop owns sessions; excluded from passthrough), delete **P**, compact/shake/handoff **P**.
- Marketplace: marketplace/install/plugins **N**, reload-plugins **P**.
- Skills: skills/skills update **N** (Skills tab).

Passthrough mechanics: `src/host/session.rs` fetches `get_available_commands` from the companion; `src/desktop/palette.rs` exposes every command except `new`/`clear`/`resume` and inserts `/name ` into the draft. `src/desktop/management.rs` intercepts `/settings`, `/setup`, `/providers`, `/plugin(s)`, `/skills` into native tabs.

## Settings, overrides, plugins, skills, providers

Covered natively. The Settings tab reads the full OMP settings registry (659 keys) with global `%USERPROFILE%\.omp\agent\config.yml` and per-checkout project override (`docs/desktop-management.md`). Providers (15 protocols), Resources (13 kinds), Plugins (13 actions) and Roles (15) are native. The CLI flag tables are the argv surface, not a config screen.

## Gaps and known deviations

1. Agents hub per-agent editing — the TUI's `/agents` hub edits per-agent model, prewalk, advisor and account-pool overrides in a dedicated editor. The desktop exposes the same keys (`task.disabledAgents`, `task.agentModelOverrides`, `task.agentPrewalk`, `task.agentAdvisor`, …) in the Settings tab's effective registry — they are protocol-default entries with no `ui:` block, so the TUI settings screen does not surface them either — but has no dedicated per-agent editor. Subagent observation is native.
2. Plan annotation re-anchoring — the TUI keeps per-path annotation state and re-anchors notes against the refined plan; the desktop keys notes by save path but clears them when a decision leaves the dialog.
3. Role-tier execution switching (applying the selected role's model after execution) is companion behavior kept for RPC parity; the TUI has no separate RPC concept for it.
