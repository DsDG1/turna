# Portable pstack

This directory contains a portable installation of [pstack](https://github.com/cursor/plugins/tree/main/pstack), version `0.15.51` from `cursor/plugins` commit `6e5454d3122958dd6a90e7299668a37cf2440ec3`, plus the `deslop`, `control-ui`, and `control-cli` skills from `cursor-team-kit`.

The skills are adapted to be harness-neutral rather than Cursor-only or Factory-only. Cursor-specific paths, tools, subagent types, model assumptions, and commands have portable equivalents documented in [`docs/portable.md`](docs/portable.md).

## Layout

- `skills/` — 60 pstack skills plus `deslop`, `control-ui`, and `control-cli`, in the universal Agent Skills layout (`.agents/skills/<name>/SKILL.md`).
- `agents/` — portable subagent prompts adapted from pstack's `agents/` definitions.
- `docs/` — upstream pstack guide and harness docs, plus `portable.md`. The upstream guide is kept for reference and may still mention Cursor-only features; `portable.md` documents the harness-neutral behavior of this installation.
- `LICENSE-pstack` and `LICENSE-cursor-team-kit` — upstream MIT licenses.

## Using with a harness

`.agents/skills/` is the universal Agent Skills path read by Droid, Cursor, OpenCode, Codex, GitHub Copilot, Gemini CLI, Pi, Windsurf, ZCode, and many other harnesses. Other harnesses can point at the same folder or link it into the path they scan. For example, Claude Code scans `.claude/skills/`:

```bash
mkdir -p .claude
ln -s ../.agents/skills .claude/skills
```

Keep the canonical copies in `.agents/skills/`. Use `skills-lock.json` at the repository root to track installed skills.

Subagent names and model selection vary by harness. Start with `/poteto-mode`; each skill detects whether your harness supports per-subagent models, custom subagent types, background execution, and structured questions, and uses the portable fallback described in `docs/portable.md` when it does not.

## Adaptations

The installed skill text replaces Cursor-only mechanisms with portable behavior:

- Per-role model settings are read from `~/.agents/pstack-models.md` instead of `~/.cursor/rules/pstack-models.mdc`.
- `poteto-agent` and `comment-sicko` are portable prompt files in `.agents/agents/`, usable as custom subagents or as prompts for a general-purpose subagent.
- `deslop`, `control-ui`, and `control-cli` are installed as normal skills in `.agents/skills/`, so nothing depends on the `cursor-team-kit` plugin.
- Structured questions use the harness's question tool when available, otherwise plain-text questions.
- `/loop` and `/create-skill` references fall back to the harness's scheduler/loop and skill-authoring mechanisms when it has them, otherwise to repeated iterations or direct `SKILL.md` authoring.
- Transcript lookups use the current harness's workspace history or transcript path instead of assuming Cursor's storage layout.
- Model IDs remain in the upstream defaults where the harness accepts them; when a harness rejects a slug or lacks per-subagent model selection, skills fall back to the closest available model or `auto`/`inherit-parent` (omit the model).
